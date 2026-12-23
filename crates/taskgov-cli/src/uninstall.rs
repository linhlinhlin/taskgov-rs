//! Clean user-scope uninstaller (`wtm uninstall [--keep-config] [--install-dir ...]`,
//! `#![forbid(unsafe_code)]`).
//!
//! Invoked from Windows Installed Apps (Add/Remove Programs) or CLI:
//! 1. Requests graceful `{"cmd":"stop"}` over Named Pipe IPC so `ServiceRestoreGuard::drop`
//!    restores all modified OS priorities, CPU sets, EcoQoS, and Power Plans.
//! 2. Stops remaining TaskGov processes inside the install `bin/` folder (excluding self PID),
//!    unregisters `TaskGov-Service`, removes Desktop & Start Menu shortcuts, cleans User `PATH`
//!    (preserving `REG_EXPAND_SZ`), removes HKCU `Uninstall\TaskGov`, and deletes installed files
//!    (using silent delayed cleanup if running from inside the locked `bin\wtm.exe`).

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use taskgov_sys::pipe_request;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const PS_UNINSTALL_SYSTEM: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
$binDir = $env:TASKGOV_BIN_DIR
$binPrefix = $binDir.TrimEnd('\') + '\'
$selfPid = [int]$env:TASKGOV_SELF_PID

Stop-ScheduledTask -TaskName 'TaskGov-Service' -ErrorAction SilentlyContinue
Unregister-ScheduledTask -TaskName 'TaskGov-Service' -Confirm:$false -ErrorAction SilentlyContinue

Get-CimInstance Win32_Process -Filter "Name='taskgov-service.exe' OR Name='wtm.exe'" -ErrorAction SilentlyContinue |
    Where-Object {
        $_.ProcessId -ne $selfPid -and
        -not [string]::IsNullOrWhiteSpace($_.ExecutablePath) -and
        $_.ExecutablePath.StartsWith($binPrefix, [System.StringComparison]::OrdinalIgnoreCase)
    } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 350

$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$desktopDir = [Environment]::GetFolderPath('Desktop')
foreach ($lnkDir in @($startMenu, $desktopDir)) {
    if (-not [string]::IsNullOrWhiteSpace($lnkDir)) {
        $lnk = Join-Path $lnkDir 'TaskGov.lnk'
        if (Test-Path -LiteralPath $lnk) {
            Remove-Item -LiteralPath $lnk -Force -ErrorAction SilentlyContinue
        }
    }
}
$msiMenuDir = Join-Path $startMenu 'TaskGov'
if (Test-Path -LiteralPath $msiMenuDir) {
    Remove-Item -LiteralPath $msiMenuDir -Recurse -Force -ErrorAction SilentlyContinue
}
Remove-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'TaskGovService' -ErrorAction SilentlyContinue

$envKey = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
if ($null -ne $envKey) {
    try {
        $rawPath = $envKey.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if (-not [string]::IsNullOrWhiteSpace($rawPath)) {
            $parts = $rawPath -split ';' | Where-Object {
                -not [string]::IsNullOrWhiteSpace($_) -and ($_.TrimEnd('\') -ine $binDir.TrimEnd('\'))
            }
            $kind = try { $envKey.GetValueKind('Path') } catch { [Microsoft.Win32.RegistryValueKind]::ExpandString }
            $envKey.SetValue('Path', ($parts -join ';'), $kind)
        }
    } finally {
        $envKey.Dispose()
    }
}

$uninstKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\TaskGov'
if (Test-Path -LiteralPath $uninstKey) {
    Remove-Item -LiteralPath $uninstKey -Recurse -Force -ErrorAction SilentlyContinue
}
"#;

const PS_DELAYED_CLEANUP: &str = r#"
Start-Sleep -Seconds 2
$target = $env:TASKGOV_CLEANUP_DIR
if (-not [string]::IsNullOrWhiteSpace($target) -and (Test-Path -LiteralPath $target)) {
    Remove-Item -LiteralPath $target -Recurse -Force -ErrorAction SilentlyContinue
}
"#;

/// Removes the per-user TaskGov installation cleanly.
pub fn run_uninstall(
    keep_config: bool,
    install_dir: Option<PathBuf>,
    pipe_name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let install_root = resolve_install_root(install_dir)?;
    let bin_dir = install_root.join("bin");

    println!("Removing TaskGov from {}...", install_root.display());

    // Gracefully stop running service over Named Pipe first so `ServiceRestoreGuard` restores OS state.
    if is_valid_local_pipe(pipe_name)
        && pipe_request(pipe_name, br#"{"cmd":"stop"}"#, 1_500).is_ok()
    {
        thread::sleep(Duration::from_millis(450));
    }

    let bin_str = bin_dir.to_string_lossy().into_owned();
    let self_pid = std::process::id().to_string();
    run_hidden_ps_env(
        PS_UNINSTALL_SYSTEM,
        &[
            ("TASKGOV_BIN_DIR", &bin_str),
            ("TASKGOV_SELF_PID", &self_pid),
        ],
    )?;

    if install_root.is_dir() {
        if keep_config {
            for sub in ["bin", "logs"] {
                let target = install_root.join(sub);
                if target.exists() && fs::remove_dir_all(&target).is_err() {
                    schedule_delayed_dir_cleanup(&target);
                }
            }
            let _ = fs::remove_file(install_root.join("onboarding.done"));
            println!(
                "TaskGov binaries and service removed. Configuration preserved at {}.",
                install_root.display()
            );
        } else {
            if fs::remove_dir_all(&install_root).is_err() {
                schedule_delayed_dir_cleanup(&install_root);
            }
            println!("TaskGov has been completely removed.");
        }
    } else {
        println!("TaskGov shortcuts, PATH entry, and scheduled task removed.");
    }

    Ok(())
}

fn is_valid_local_pipe(pipe_name: &str) -> bool {
    let Some(suffix) = pipe_name.strip_prefix(r"\\.\pipe\") else {
        return false;
    };
    !suffix.is_empty()
        && pipe_name.len() <= 256
        && !suffix.contains("..")
        && !suffix.bytes().any(|b| {
            b < 0x20
                || matches!(
                    b,
                    b'"' | b'\'' | b'/' | b'\\' | b'<' | b'>' | b'|' | b'?' | b'*'
                )
        })
}

fn resolve_install_root(explicit: Option<PathBuf>) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(dir) = explicit {
        return Ok(dir);
    }
    // If executing from `<root>\bin\wtm.exe`, infer `<root>` cleanly for custom installs.
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            if bin_dir
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
            {
                if let Some(parent) = bin_dir.parent() {
                    if parent.join("taskgov.toml").is_file()
                        || bin_dir.join("taskgov-service.exe").is_file()
                    {
                        return Ok(parent.to_path_buf());
                    }
                }
            }
        }
    }
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        if !local_app_data.trim().is_empty() {
            return Ok(PathBuf::from(local_app_data).join("TaskGov"));
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            return Ok(PathBuf::from(profile)
                .join("AppData")
                .join("Local")
                .join("TaskGov"));
        }
    }
    Err("Unable to resolve LOCALAPPDATA or USERPROFILE".into())
}

fn schedule_delayed_dir_cleanup(target: &Path) {
    let encoded = encode_ps_utf16le_base64(PS_DELAYED_CLEANUP);
    let _ = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-EncodedCommand",
            &encoded,
        ])
        .env("TASKGOV_CLEANUP_DIR", target.as_os_str())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

fn encode_ps_utf16le_base64(script: &str) -> String {
    let wrapped = format!(
        "[Console]::InputEncoding = [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)\r\n\
         $OutputEncoding = [Console]::OutputEncoding\r\n\
         {script}"
    );
    let mut bytes = Vec::with_capacity(wrapped.len() * 2);
    for unit in wrapped.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    base64_encode(&bytes)
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn run_hidden_ps_env(script: &str, envs: &[(&str, &str)]) -> Result<(), String> {
    let encoded = encode_ps_utf16le_base64(script);
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
        &encoded,
    ])
    .creation_flags(CREATE_NO_WINDOW);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to invoke PowerShell: {e}"))?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("Uninstall script exited with {:?}", output.status.code())
        } else {
            stderr
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstall_scripts_use_env_vars_literal_paths_and_self_pid_guard() {
        assert!(PS_UNINSTALL_SYSTEM.contains("$env:TASKGOV_BIN_DIR"));
        assert!(PS_UNINSTALL_SYSTEM.contains("$env:TASKGOV_SELF_PID"));
        assert!(PS_UNINSTALL_SYSTEM.contains("StartsWith($binPrefix"));
        assert!(PS_UNINSTALL_SYSTEM.contains("-LiteralPath"));
        assert!(!PS_UNINSTALL_SYSTEM.contains("-ne $PID"));
        assert!(!PS_UNINSTALL_SYSTEM.to_ascii_lowercase().contains(".vbs"));
        assert!(PS_DELAYED_CLEANUP.contains("$env:TASKGOV_CLEANUP_DIR"));
        assert!(PS_DELAYED_CLEANUP.contains("-LiteralPath"));
    }

    #[test]
    fn encodes_utf16le_base64_cleanly() {
        let enc = encode_ps_utf16le_base64("Write-Output 'TaskGov'");
        assert!(!enc.is_empty());
        assert_eq!(enc.len() % 4, 0);
        assert!(enc
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')));
    }
}
