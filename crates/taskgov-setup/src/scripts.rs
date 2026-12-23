//! CLI argument parsing and constant environment-bound PowerShell provisioning scripts
//! (`#[forbid(unsafe_code)]`).
//!
//! Zero dynamic interpolation into PowerShell source code: every path, URL, PID, and argument
//! is supplied exclusively via child environment variables (`$env:TASKGOV_*`).

use std::path::PathBuf;

use crate::i18n::SetupLocale;

pub(crate) const DEFAULT_PIPE_NAME: &str = r"\\.\pipe\taskgov-rs-v1";
pub(crate) const DEFAULT_DOWNLOAD_URL: &str =
    "https://github.com/linhlinhlin/taskgov-rs/releases/latest/download/wtm-windows-x86_64.exe";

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

pub(crate) const PS_STOP_EXISTING: &str = r#"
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

pub(crate) const PS_DOWNLOAD_FILE: &str = r#"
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

pub(crate) const PS_CONFIGURE_SYSTEM: &str = r#"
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
