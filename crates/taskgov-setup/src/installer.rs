//! Safe Rust installation pipeline, crash-recovering service supervisor, and shortcut launcher
//! (`#[forbid(unsafe_code)]`).
//!
//! Zero dynamic interpolation into PowerShell source code (all values pass via `$env:TASKGOV_*`),
//! HTTPS-only + SHA-256 verified downloads, transactional rollback on binary swap, graceful IPC
//! shutdown prior to upgrade, and Win32 Job Object supervisor isolation.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::i18n::{strings, SetupLocale};
use crate::ps_helpers::{
    atomic_swap_file, derive_checksums_url, lookup_sha256_in_sums, normalize_dir_path,
    quote_win32_arg, run_hidden_ps_env, sha256_bytes_hex, sha256_file_hex, url_filename,
    validate_https_url, validate_local_pipe_name, validate_pe_binary, CREATE_NO_WINDOW,
};
use crate::win_ipc::{
    broadcast_environment_change, decompress_xpress_huff, probe_service_pipe_ping,
    run_supervised_child, send_pipe_stop,
};

include!(concat!(env!("OUT_DIR"), "/embedded_payload.rs"));

const APP_DISPLAY_VERSION: &str = "0.9.0";
const DEFAULT_PIPE_NAME: &str = r"\\.\pipe\taskgov-rs-v1";
const DEFAULT_DOWNLOAD_URL: &str =
    "https://github.com/linhlinhlin/taskgov-rs/releases/latest/download/wtm-windows-x86_64.exe";
const MIN_VALID_EXE_BYTES: u64 = 500_000;
const MAX_CHECKSUMS_FILE_BYTES: u64 = 1024 * 1024;

const PS_STOP_EXISTING: &str = r#"
$binPrefix = $env:TASKGOV_BIN_DIR.TrimEnd('\') + '\'
$selfPid = [int]$env:TASKGOV_SELF_PID
Stop-ScheduledTask -TaskName 'TaskGov-Service' -ErrorAction SilentlyContinue
Get-CimInstance Win32_Process -Filter "Name='taskgov-service.exe' OR Name='wtm.exe'" -ErrorAction SilentlyContinue |
    Where-Object {
        $_.ProcessId -ne $selfPid -and
        -not [string]::IsNullOrWhiteSpace($_.ExecutablePath) -and
        $_.ExecutablePath.StartsWith($binPrefix, [System.StringComparison]::OrdinalIgnoreCase)
    } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 350
"#;

const PS_DOWNLOAD_FILE: &str = r#"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$uri = [Uri]$env:TASKGOV_URL
if ($uri.Scheme -ne 'https') { throw 'Only https:// URLs are permitted.' }
$req = [System.Net.HttpWebRequest]::Create($uri)
$req.UserAgent = 'TaskGovSetup/' + $env:TASKGOV_VER
$resp = $req.GetResponse()
if ($resp.ResponseUri.Scheme -ne 'https') {
    $resp.Dispose()
    throw 'Redirected download URL must remain https://.'
}
$total = $resp.ContentLength
$inStream = $resp.GetResponseStream()
$outStream = [System.IO.File]::Create($env:TASKGOV_DST)
$buf = New-Object byte[] 65536
$read = 0L
$lastPct = -1
try {
    while (($n = $inStream.Read($buf, 0, $buf.Length)) -gt 0) {
        $outStream.Write($buf, 0, $n)
        $read += $n
        if ($total -gt 0 -and -not [string]::IsNullOrWhiteSpace($env:TASKGOV_PROG)) {
            $pct = [int](($read * 100L) / $total)
            if ($pct -ne $lastPct) {
                $lastPct = $pct
                try { [System.IO.File]::WriteAllText($env:TASKGOV_PROG, "$pct") } catch {}
            }
        }
    }
} finally {
    $outStream.Dispose()
    $inStream.Dispose()
    $resp.Dispose()
}
"#;

const PS_CONFIGURE_SYSTEM: &str = r#"
$binDir = $env:TASKGOV_BIN_DIR
$installRoot = $env:TASKGOV_INSTALL_ROOT
$wtmExe = $env:TASKGOV_WTM_EXE
$svcExe = $env:TASKGOV_SVC_EXE
$svcArgs = $env:TASKGOV_SVC_ARGS
$guiArgs = $env:TASKGOV_GUI_ARGS
$uninstCmd = $env:TASKGOV_UNINST_CMD
$appVer = $env:TASKGOV_VER

# Preserve REG_EXPAND_SZ when updating User PATH
$envKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
if ($null -ne $envKey) {
    try {
        $rawPath = $envKey.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $segments = @()
        if (-not [string]::IsNullOrWhiteSpace($rawPath)) {
            $segments = $rawPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
        }
        $hasBin = $segments | Where-Object { $_.TrimEnd('\') -ieq $binDir.TrimEnd('\') }
        if (-not $hasBin) {
            $nextPath = if ($segments.Count -eq 0) { $binDir } else { ($segments -join ';') + ';' + $binDir }
            $kind = try { $envKey.GetValueKind('Path') } catch { [Microsoft.Win32.RegistryValueKind]::ExpandString }
            $envKey.SetValue('Path', $nextPath, $kind)
        }
    } catch {
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        $segments = @()
        if (-not [string]::IsNullOrWhiteSpace($userPath)) {
            $segments = $userPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
        }
        if (-not ($segments | Where-Object { $_.TrimEnd('\') -ieq $binDir.TrimEnd('\') })) {
            $nextPath = if ($segments.Count -eq 0) { $binDir } else { ($segments -join ';') + ';' + $binDir }
            [Environment]::SetEnvironmentVariable('Path', $nextPath, 'User')
        }
    } finally {
        $envKey.Dispose()
    }
}

$execQuoted = '"' + $svcExe + '"'
$action = New-ScheduledTaskAction -Execute $execQuoted -Argument $svcArgs
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Days 0) -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1)
try {
    Register-ScheduledTask -TaskName 'TaskGov-Service' -Action $action -Trigger $trigger -Settings $settings -Force | Out-Null
    Start-ScheduledTask -TaskName 'TaskGov-Service'
} catch {
    Start-Process -FilePath $svcExe -ArgumentList $svcArgs
}

$ws = New-Object -ComObject WScript.Shell
$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$desktopDir = [Environment]::GetFolderPath('Desktop')
foreach ($lnkDir in @($startMenu, $desktopDir)) {
    if (-not [string]::IsNullOrWhiteSpace($lnkDir) -and (Test-Path -LiteralPath $lnkDir)) {
        $lnkPath = Join-Path $lnkDir 'TaskGov.lnk'
        $sc = $ws.CreateShortcut($lnkPath)
        $sc.TargetPath = $svcExe
        $sc.Arguments = $guiArgs
        $sc.WorkingDirectory = $binDir
        $sc.IconLocation = "$svcExe,0"
        $sc.Description = 'TaskGov — Deterministic Windows Process Manager & Resource Governor'
        $sc.Save()
    }
}

$uninstKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\TaskGov'
New-Item -Path $uninstKey -Force | Out-Null
Set-ItemProperty -Path $uninstKey -Name 'DisplayName' -Value 'TaskGov'
Set-ItemProperty -Path $uninstKey -Name 'DisplayVersion' -Value $appVer
Set-ItemProperty -Path $uninstKey -Name 'Publisher' -Value 'TaskGov-RS'
Set-ItemProperty -Path $uninstKey -Name 'DisplayIcon' -Value "$svcExe,0"
Set-ItemProperty -Path $uninstKey -Name 'InstallLocation' -Value $installRoot
Set-ItemProperty -Path $uninstKey -Name 'UninstallString' -Value $uninstCmd
Set-ItemProperty -Path $uninstKey -Name 'NoModify' -Type DWord -Value 1
Set-ItemProperty -Path $uninstKey -Name 'NoRepair' -Type DWord -Value 1
"#;

#[derive(Debug, Clone)]
pub struct SetupArgs {
    pub local_bin: Option<PathBuf>,
    pub download_url: String,
    pub checksums_url: Option<String>,
    pub expected_sha256: Option<String>,
    pub install_dir: Option<PathBuf>,
    pub pipe_name: String,
    pub preview_only: bool,
    pub preview_error: bool,
    pub screenshot: Option<PathBuf>,
    pub no_launch: bool,
    pub supervise: bool,
    pub launch_gui: bool,
    pub welcome: bool,
    pub verify_embedded: bool,
    pub lang_override: Option<SetupLocale>,
    pub theme_override: Option<bool>,
}

impl SetupArgs {
    pub fn parse_from_env() -> Self {
        let mut out = Self {
            local_bin: None,
            download_url: DEFAULT_DOWNLOAD_URL.to_string(),
            checksums_url: None,
            expected_sha256: None,
            install_dir: None,
            pipe_name: DEFAULT_PIPE_NAME.to_string(),
            preview_only: false,
            preview_error: false,
            screenshot: None,
            no_launch: false,
            supervise: false,
            launch_gui: false,
            welcome: false,
            verify_embedded: false,
            lang_override: None,
            theme_override: None,
        };
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--preview" => out.preview_only = true,
                "--preview-error" => out.preview_error = true,
                "--no-launch" => out.no_launch = true,
                "--supervise" => out.supervise = true,
                "--launch-gui" => out.launch_gui = true,
                "--welcome" => out.welcome = true,
                "--verify-embedded" => out.verify_embedded = true,
                "--local-bin" => {
                    if let Some(v) = args.next() {
                        out.local_bin = Some(PathBuf::from(v));
                    }
                }
                "--download-url" => {
                    if let Some(v) = args.next() {
                        out.download_url = v;
                    }
                }
                "--checksums-url" => {
                    if let Some(v) = args.next() {
                        out.checksums_url = Some(v);
                    }
                }
                "--sha256" => {
                    if let Some(v) = args.next() {
                        out.expected_sha256 = Some(v.trim().to_ascii_lowercase());
                    }
                }
                "--install-dir" => {
                    if let Some(v) = args.next() {
                        out.install_dir = Some(PathBuf::from(v));
                    }
                }
                "--pipe" => {
                    if let Some(v) = args.next() {
                        out.pipe_name = v;
                    }
                }
                "--screenshot" => {
                    if let Some(v) = args.next() {
                        out.screenshot = Some(PathBuf::from(v));
                    }
                }
                "--lang" => {
                    if let Some(v) = args.next() {
                        out.lang_override = SetupLocale::parse(&v);
                    }
                }
                "--theme" => {
                    if let Some(v) = args.next() {
                        out.theme_override = match v.trim().to_ascii_lowercase().as_str() {
                            "light" => Some(true),
                            "dark" => Some(false),
                            _ => None,
                        };
                    }
                }
                _ => {}
            }
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct UiProgress {
    pub title: String,
    pub subtitle: String,
    /// `None` = smooth indeterminate glide; `Some(0..=100)` = monotonic determinate target.
    pub target_percent: Option<u8>,
    pub failed: bool,
    pub finished: bool,
}

impl Default for UiProgress {
    fn default() -> Self {
        Self {
            title: "Preparing TaskGov…".to_string(),
            subtitle: "Setting up your local installation".to_string(),
            target_percent: None,
            failed: false,
            finished: false,
        }
    }
}

pub(crate) fn resolve_install_root(explicit: Option<&PathBuf>) -> Result<PathBuf, String> {
    if let Some(dir) = explicit {
        return Ok(normalize_dir_path(dir));
    }
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        if !local_app.trim().is_empty() {
            return Ok(normalize_dir_path(
                &PathBuf::from(local_app).join("TaskGov"),
            ));
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            return Ok(normalize_dir_path(
                &PathBuf::from(profile)
                    .join("AppData")
                    .join("Local")
                    .join("TaskGov"),
            ));
        }
    }
    Err("Could not determine LOCALAPPDATA or USERPROFILE directory.".to_string())
}

/// Zero-console native Windows service supervisor (zero VBScript).
///
/// Hosts `wtm.exe service run --console` inside a Win32 Job Object (`KILL_ON_JOB_CLOSE`),
/// exits `0` on intentional graceful stop (`code == 0`), and automatically restarts on
/// unexpected non-zero crashes with bounded exponential backoff while logging diagnostics.
pub fn run_service_supervisor(args: &SetupArgs) -> i32 {
    if validate_local_pipe_name(&args.pipe_name).is_err() {
        return 2;
    }
    let Ok(root) = resolve_install_root(args.install_dir.as_ref()) else {
        return 2;
    };
    let bin_dir = root.join("bin");
    let log_dir = root.join("logs");
    let _ = fs::create_dir_all(&log_dir);
    let wtm_exe = bin_dir.join("wtm.exe");
    let cfg_path = root.join("taskgov.toml");
    let stderr_log = log_dir.join("service_stderr.log");

    if !wtm_exe.is_file() {
        append_setup_log(
            &log_dir,
            &format!("supervisor: missing binary at {}", wtm_exe.display()),
        );
        return 3;
    }

    let mut child_args = vec![
        "service".to_string(),
        "run".to_string(),
        "--console".to_string(),
        "--pipe".to_string(),
        args.pipe_name.clone(),
    ];
    if cfg_path.is_file() {
        child_args.push("--config".to_string());
        child_args.push(cfg_path.to_string_lossy().into_owned());
    }

    let mut backoff_secs: u64 = 1;
    loop {
        let started = Instant::now();
        match run_supervised_child(&wtm_exe, &child_args, &stderr_log) {
            Ok(0) => {
                append_setup_log(&log_dir, "supervisor: wtm service exited cleanly (code 0)");
                return 0;
            }
            Ok(code) => {
                if started.elapsed() >= Duration::from_secs(60) {
                    backoff_secs = 1;
                }
                append_setup_log(
                    &log_dir,
                    &format!("supervisor: wtm service exited unexpectedly (code {code}); restarting in {backoff_secs}s"),
                );
                std::thread::sleep(Duration::from_secs(backoff_secs));
                backoff_secs = (backoff_secs * 2).min(30);
            }
            Err(err) => {
                append_setup_log(&log_dir, &format!("supervisor: {err}"));
                return 4;
            }
        }
    }
}

/// Zero-console Desktop/Start Menu shortcut launcher spawning `wtm.exe gui` cleanly.
pub fn run_gui_launcher(args: &SetupArgs) -> i32 {
    if validate_local_pipe_name(&args.pipe_name).is_err() {
        return 2;
    }
    let Ok(root) = resolve_install_root(args.install_dir.as_ref()) else {
        return 2;
    };
    let wtm_exe = root.join("bin").join("wtm.exe");
    if !wtm_exe.is_file() {
        return 3;
    }
    let mut cmd = Command::new(&wtm_exe);
    cmd.args(["gui", "--pipe", &args.pipe_name]);
    if args.welcome {
        cmd.arg("--welcome");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    match cmd.spawn() {
        Ok(_) => 0,
        Err(_) => 4,
    }
}

/// Zero-mutation integrity self-test for the self-contained offline installer (`--verify-embedded`):
/// decompresses the embedded `XPRESS_HUFF` payload in memory and verifies exact byte length,
/// PE `"MZ"` magic, and compile-time FIPS 180-4 SHA-256 digest without touching disk or registry.
pub fn verify_embedded_payload() -> i32 {
    if !HAS_EMBEDDED_WTM {
        return 2;
    }
    let Ok(raw) = decompress_xpress_huff(EMBEDDED_WTM_DATA, EMBEDDED_WTM_ORIG_LEN) else {
        return 3;
    };
    if (raw.len() as u64) < MIN_VALID_EXE_BYTES || !raw.starts_with(b"MZ") {
        return 4;
    }
    if sha256_bytes_hex(&raw) != EMBEDDED_WTM_SHA256 {
        return 5;
    }
    0
}

/// Strictly monotonic progress update (never moves backward once determinate).
pub(crate) fn update_ui(
    state: &Arc<Mutex<UiProgress>>,
    title: &str,
    subtitle: &str,
    percent: Option<u8>,
) {
    if let Ok(mut guard) = state.lock() {
        guard.title = title.to_string();
        guard.subtitle = subtitle.to_string();
        guard.target_percent = match (guard.target_percent, percent) {
            (Some(prev), Some(next)) => Some(prev.max(next.min(100))),
            (None, Some(next)) => Some(next.min(100)),
            (prev, None) => prev,
        };
        guard.failed = false;
    }
}

fn set_error(state: &Arc<Mutex<UiProgress>>, locale: SetupLocale, msg: &str) {
    let t = strings(locale);
    if let Ok(mut guard) = state.lock() {
        guard.title = t.error_title.to_string();
        guard.subtitle = msg.to_string();
        guard.target_percent = Some(0);
        guard.failed = true;
    }
}

fn append_setup_log(log_dir: &Path, line: &str) {
    let _ = fs::create_dir_all(log_dir);
    let path = log_dir.join("setup.log");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{line}");
    }
}

fn find_adjacent_wtm() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    for name in ["wtm.exe", "wtm-windows-x86_64.exe"] {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn build_service_task_arguments(install_root: &Path, pipe_name: &str) -> String {
    let norm = normalize_dir_path(install_root);
    format!(
        "--supervise --install-dir {} --pipe {}",
        quote_win32_arg(&norm.to_string_lossy()),
        quote_win32_arg(pipe_name),
    )
}

pub(crate) fn build_gui_shortcut_arguments(install_root: &Path, pipe_name: &str) -> String {
    let norm = normalize_dir_path(install_root);
    format!(
        "--launch-gui --install-dir {} --pipe {}",
        quote_win32_arg(&norm.to_string_lossy()),
        quote_win32_arg(pipe_name),
    )
}

pub(crate) fn build_uninstall_command(
    wtm_exe: &Path,
    install_root: &Path,
    pipe_name: &str,
) -> String {
    let norm = normalize_dir_path(install_root);
    format!(
        "{} uninstall --install-dir {} --pipe {}",
        quote_win32_arg(&wtm_exe.to_string_lossy()),
        quote_win32_arg(&norm.to_string_lossy()),
        quote_win32_arg(pipe_name),
    )
}

pub fn run_install_pipeline(
    args: SetupArgs,
    locale: SetupLocale,
    state: Arc<Mutex<UiProgress>>,
    cancel: Arc<AtomicBool>,
) {
    let t = strings(locale);
    if args.preview_error {
        update_ui(&state, t.starting_title, t.starting_sub, Some(84));
        std::thread::sleep(Duration::from_millis(500));
        set_error(&state, locale, t.error_pipe_sub);
        return;
    }

    if args.preview_only {
        let stages: &[(&str, &str, Option<u8>, u64)] = &[
            (t.preparing_title, t.zero_config_sub, None, 900),
            (t.downloading_title, t.downloading_sub, Some(22), 550),
            (t.downloading_title, t.verifying_sha_sub, Some(52), 650),
            (t.installing_title, t.configuring_sub, Some(78), 750),
            (t.starting_title, t.starting_sub, Some(94), 650),
            (t.ready_title, t.ready_sub, Some(100), 900),
        ];
        for (title, sub, pct, wait_ms) in stages {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            update_ui(&state, title, sub, *pct);
            std::thread::sleep(Duration::from_millis(*wait_ms));
        }
        if let Ok(mut guard) = state.lock() {
            guard.finished = true;
        }
        return;
    }

    if let Err(err) = execute_silent_install(&args, locale, &state, &cancel) {
        if let Ok(root) = resolve_install_root(args.install_dir.as_ref()) {
            append_setup_log(&root.join("logs"), &format!("INSTALL_ERROR: {err}"));
        }
        set_error(&state, locale, &err);
        return;
    }

    if let Ok(mut guard) = state.lock() {
        guard.title = t.ready_title.to_string();
        guard.subtitle = t.ready_sub.to_string();
        guard.target_percent = Some(100);
        guard.finished = true;
    }
}

fn execute_silent_install(
    args: &SetupArgs,
    locale: SetupLocale,
    state: &Arc<Mutex<UiProgress>>,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    let t = strings(locale);
    validate_local_pipe_name(&args.pipe_name)?;
    let install_root = resolve_install_root(args.install_dir.as_ref())?;
    let bin_dir = install_root.join("bin");
    let log_dir = install_root.join("logs");
    let dst_wtm = bin_dir.join("wtm.exe");
    let service_exe = bin_dir.join("taskgov-service.exe");
    let cfg_path = install_root.join("taskgov.toml");

    fs::create_dir_all(&bin_dir)
        .map_err(|e| format!("Could not create installation folder: {e}"))?;
    fs::create_dir_all(&log_dir).map_err(|e| format!("Could not create log folder: {e}"))?;
    append_setup_log(&log_dir, "=== TaskGovSetup start ===");

    // Step 1: Gracefully ask running service to stop (runs ServiceRestoreGuard!), then clean locks
    update_ui(state, t.preparing_title, t.stopping_sub, None);
    if send_pipe_stop(&args.pipe_name, 1_500) {
        std::thread::sleep(Duration::from_millis(450));
    }
    let self_pid = std::process::id().to_string();
    let bin_dir_str = bin_dir.to_string_lossy().into_owned();
    let _ = run_hidden_ps_env(
        PS_STOP_EXISTING,
        &[
            ("TASKGOV_BIN_DIR", &bin_dir_str),
            ("TASKGOV_SELF_PID", &self_pid),
        ],
    );
    if cancel.load(Ordering::Relaxed) {
        return Err("Installation cancelled by user.".to_string());
    }

    // Step 2: Acquire & integrity-verify `wtm.exe`
    // Priority: (1) explicit `--local-bin`, (2) SHA-256-pinned embedded offline payload
    // (defeating Downloads-folder binary planting), (3) sibling `wtm.exe`, (4) HTTPS + SHA256SUMS.
    let tmp_wtm = bin_dir.join("wtm.download.tmp.exe");
    if let Some(ref src) = args.local_bin {
        update_ui(state, t.installing_title, t.verifying_local_sub, Some(50));
        fs::copy(src, &tmp_wtm)
            .map_err(|e| format!("Could not copy binary from {}: {e}", src.display()))?;
        if let Some(ref want) = args.expected_sha256 {
            let got = sha256_file_hex(&tmp_wtm)?;
            if got != *want {
                let _ = fs::remove_file(&tmp_wtm);
                return Err("Local binary SHA-256 verification failed.".to_string());
            }
        }
    } else if HAS_EMBEDDED_WTM {
        update_ui(
            state,
            t.installing_title,
            t.extracting_offline_sub,
            Some(38),
        );
        let raw = decompress_xpress_huff(EMBEDDED_WTM_DATA, EMBEDDED_WTM_ORIG_LEN)?;
        update_ui(state, t.installing_title, t.verifying_sha_sub, Some(60));
        let got = sha256_bytes_hex(&raw);
        if got != EMBEDDED_WTM_SHA256 {
            return Err("Embedded offline payload failed SHA-256 verification.".to_string());
        }
        if let Some(ref want) = args.expected_sha256 {
            if got != *want {
                return Err("Embedded offline payload did not match --sha256.".to_string());
            }
        }
        fs::write(&tmp_wtm, &raw).map_err(|e| format!("Could not write extracted wtm.exe: {e}"))?;
    } else if let Some(src) = find_adjacent_wtm() {
        update_ui(state, t.installing_title, t.verifying_local_sub, Some(50));
        fs::copy(&src, &tmp_wtm)
            .map_err(|e| format!("Could not copy binary from {}: {e}", src.display()))?;
        if let Some(ref want) = args.expected_sha256 {
            let got = sha256_file_hex(&tmp_wtm)?;
            if got != *want {
                let _ = fs::remove_file(&tmp_wtm);
                return Err("Local binary SHA-256 verification failed.".to_string());
            }
        }
    } else {
        validate_https_url(&args.download_url)?;
        let expected_hash = resolve_expected_remote_sha256(args, &bin_dir, &log_dir)?;

        update_ui(state, t.downloading_title, t.downloading_sub, Some(14));
        let prog_file = bin_dir.join("setup.progress");
        let _ = fs::remove_file(&prog_file);

        let poller_state = Arc::clone(state);
        let poller_path = prog_file.clone();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let dl_title = t.downloading_title;
        let dl_sub = t.downloading_sub;
        let poller = std::thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                if let Ok(raw) = fs::read_to_string(&poller_path) {
                    if let Ok(dl_pct) = raw.trim().parse::<u8>() {
                        let mapped = 14 + (u16::from(dl_pct.min(100)) * 46 / 100) as u8;
                        update_ui(&poller_state, dl_title, dl_sub, Some(mapped));
                    }
                }
                std::thread::sleep(Duration::from_millis(120));
            }
        });

        let tmp_str = tmp_wtm.to_string_lossy().into_owned();
        let prog_str = prog_file.to_string_lossy().into_owned();
        let dl_res = run_hidden_ps_env(
            PS_DOWNLOAD_FILE,
            &[
                ("TASKGOV_URL", &args.download_url),
                ("TASKGOV_DST", &tmp_str),
                ("TASKGOV_PROG", &prog_str),
                ("TASKGOV_VER", APP_DISPLAY_VERSION),
            ],
        );
        stop_flag.store(true, Ordering::Relaxed);
        let _ = poller.join();
        let _ = fs::remove_file(&prog_file);
        if let Err(raw) = dl_res {
            let _ = fs::remove_file(&tmp_wtm);
            append_setup_log(&log_dir, &format!("download error: {raw}"));
            return Err("Could not download TaskGov. Check your internet connection.".to_string());
        }

        update_ui(state, t.installing_title, t.verifying_sha_sub, Some(64));
        let actual_hash = sha256_file_hex(&tmp_wtm)?;
        if actual_hash != expected_hash {
            let _ = fs::remove_file(&tmp_wtm);
            append_setup_log(
                &log_dir,
                &format!("sha256 mismatch: expected={expected_hash} actual={actual_hash}"),
            );
            return Err("Downloaded executable failed SHA-256 integrity verification.".to_string());
        }
    }

    if let Err(msg) = validate_pe_binary(&tmp_wtm, MIN_VALID_EXE_BYTES) {
        let _ = fs::remove_file(&tmp_wtm);
        return Err(msg);
    }
    atomic_swap_file(&tmp_wtm, &dst_wtm, "wtm.old.exe")?;

    // Install self as zero-console native Windows service supervisor & GUI launcher
    if let Ok(self_exe) = std::env::current_exe() {
        if !self_exe
            .to_string_lossy()
            .eq_ignore_ascii_case(&service_exe.to_string_lossy())
        {
            let tmp_svc = bin_dir.join("taskgov-service.tmp.exe");
            fs::copy(&self_exe, &tmp_svc)
                .map_err(|e| format!("Could not install background launcher: {e}"))?;
            atomic_swap_file(&tmp_svc, &service_exe, "taskgov-service.old.exe")?;
        }
    }

    // Initialize default taskgov.toml on fresh install (never overwrite user config)
    if !cfg_path.is_file() {
        let _ = Command::new(&dst_wtm)
            .args(["config", "init", "--path"])
            .arg(&cfg_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }

    // Step 3: Register User PATH, Logon Scheduled Task, Desktop/Start Menu shortcuts & Installed Apps
    update_ui(state, t.installing_title, t.configuring_sub, Some(78));
    let svc_args = build_service_task_arguments(&install_root, &args.pipe_name);
    let gui_args = build_gui_shortcut_arguments(&install_root, &args.pipe_name);
    let uninst_cmd = build_uninstall_command(&dst_wtm, &install_root, &args.pipe_name);
    let root_str = install_root.to_string_lossy().into_owned();
    let wtm_str = dst_wtm.to_string_lossy().into_owned();
    let svc_str = service_exe.to_string_lossy().into_owned();

    if let Err(raw) = run_hidden_ps_env(
        PS_CONFIGURE_SYSTEM,
        &[
            ("TASKGOV_BIN_DIR", &bin_dir_str),
            ("TASKGOV_INSTALL_ROOT", &root_str),
            ("TASKGOV_WTM_EXE", &wtm_str),
            ("TASKGOV_SVC_EXE", &svc_str),
            ("TASKGOV_SVC_ARGS", &svc_args),
            ("TASKGOV_GUI_ARGS", &gui_args),
            ("TASKGOV_UNINST_CMD", &uninst_cmd),
            ("TASKGOV_VER", APP_DISPLAY_VERSION),
        ],
    ) {
        append_setup_log(&log_dir, &format!("configure error: {raw}"));
        return Err("Could not register background service. Check setup.log.".to_string());
    }
    broadcast_environment_change();

    // Step 4: Bounded Win32 OVERLAPPED Named Pipe readiness probe
    update_ui(state, t.starting_title, t.starting_sub, Some(92));
    let mut ready = false;
    for _ in 0..35 {
        if probe_service_pipe_ping(&args.pipe_name, 500) {
            ready = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    if !ready {
        append_setup_log(
            &log_dir,
            &format!("pipe readiness timed out on {}", args.pipe_name),
        );
        return Err(t.error_pipe_sub.to_string());
    }

    append_setup_log(&log_dir, "=== TaskGovSetup complete ===");

    if !args.no_launch {
        let _ = Command::new(&dst_wtm)
            .args(["gui", "--welcome", "--pipe", &args.pipe_name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    Ok(())
}

fn resolve_expected_remote_sha256(
    args: &SetupArgs,
    bin_dir: &Path,
    log_dir: &Path,
) -> Result<String, String> {
    if let Some(ref explicit) = args.expected_sha256 {
        if explicit.len() == 64 && explicit.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(explicit.clone());
        }
        return Err("Invalid --sha256 digest format (expected 64 hex chars).".to_string());
    }
    let sums_url = args
        .checksums_url
        .clone()
        .or_else(|| derive_checksums_url(&args.download_url))
        .ok_or_else(|| "Could not derive SHA256SUMS.txt URL; pass --sha256.".to_string())?;
    validate_https_url(&sums_url)?;
    let target_name = url_filename(&args.download_url).unwrap_or("wtm-windows-x86_64.exe");

    let tmp_sums = bin_dir.join("SHA256SUMS.download.tmp");
    let sums_dst = tmp_sums.to_string_lossy().into_owned();
    let dl = run_hidden_ps_env(
        PS_DOWNLOAD_FILE,
        &[
            ("TASKGOV_URL", &sums_url),
            ("TASKGOV_DST", &sums_dst),
            ("TASKGOV_PROG", ""),
            ("TASKGOV_VER", APP_DISPLAY_VERSION),
        ],
    );
    if let Err(raw) = dl {
        let _ = fs::remove_file(&tmp_sums);
        append_setup_log(log_dir, &format!("SHA256SUMS download error: {raw}"));
        return Err("Could not fetch SHA256SUMS.txt to verify download integrity.".to_string());
    }
    let sums_len = fs::metadata(&tmp_sums).map(|m| m.len()).unwrap_or(0);
    if sums_len == 0 || sums_len > MAX_CHECKSUMS_FILE_BYTES {
        let _ = fs::remove_file(&tmp_sums);
        return Err("SHA256SUMS.txt size is invalid or exceeds 1 MiB limit.".to_string());
    }
    let text =
        fs::read_to_string(&tmp_sums).map_err(|e| format!("Could not read SHA256SUMS.txt: {e}"))?;
    let _ = fs::remove_file(&tmp_sums);

    lookup_sha256_in_sums(&text, target_name)
        .ok_or_else(|| format!("SHA256SUMS.txt did not contain a valid digest for {target_name}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_task_and_shortcut_arguments_handle_trailing_backslash_and_no_vbscript() {
        let root = Path::new(r"C:\My TaskGov\");
        let svc = build_service_task_arguments(root, DEFAULT_PIPE_NAME);
        let gui = build_gui_shortcut_arguments(root, DEFAULT_PIPE_NAME);
        let uninst = build_uninstall_command(&root.join("bin\\wtm.exe"), root, DEFAULT_PIPE_NAME);
        assert!(svc.contains(r#"--install-dir "C:\My TaskGov""#));
        assert!(gui.contains(r#"--install-dir "C:\My TaskGov""#));
        assert!(uninst.contains(r#"uninstall --install-dir "C:\My TaskGov""#));
        assert!(!svc.to_ascii_lowercase().contains(".vbs"));
        assert!(!gui.to_ascii_lowercase().contains(".vbs"));
    }

    #[test]
    fn progress_updates_stay_strictly_monotonic() {
        let state = Arc::new(Mutex::new(UiProgress::default()));
        update_ui(&state, "Downloading", "", Some(44));
        update_ui(&state, "Glitch", "", Some(10));
        assert_eq!(state.lock().unwrap().target_percent, Some(44));
        update_ui(&state, "Installing", "", Some(82));
        assert_eq!(state.lock().unwrap().target_percent, Some(82));
    }

    #[test]
    fn powershell_scripts_never_interpolate_user_strings() {
        for script in [PS_STOP_EXISTING, PS_DOWNLOAD_FILE, PS_CONFIGURE_SYSTEM] {
            assert!(script.contains("$env:TASKGOV_"));
            assert!(!script.contains("{bin_dir}"));
            assert!(!script.contains("{url}"));
        }
    }
}
