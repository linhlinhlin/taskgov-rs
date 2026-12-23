//! Native Windows Startup Apps enumeration and `StartupApproved` enable/disable control.
//!
//! Reads the exact same Registry `Run` / `WOW6432Node\Run` keys, shell Startup folders, and
//! `Explorer\StartupApproved\{Run,Run32,StartupFolder}` binary state flags used by Windows 11
//! Task Manager — zero PowerShell spawning and 100% RAII `OwnedRegKey` cleanup.

use core::ptr;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegEnumValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_BINARY,
    REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ,
};

use crate::{SysError, SysResult};

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32_SUBKEY: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED_RUN_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const APPROVED_RUN32_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32";
const APPROVED_FOLDER_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

struct OwnedRegKey(HKEY);

impl OwnedRegKey {
    fn open_read(root: HKEY, subkey: &str) -> Option<Self> {
        let wide = to_wide_nul(subkey);
        let mut hkey: HKEY = ptr::null_mut();
        let rc = unsafe {
            RegOpenKeyExW(
                root,
                wide.as_ptr(),
                0,
                KEY_READ | KEY_WOW64_64KEY,
                &mut hkey,
            )
        };
        if rc == ERROR_SUCCESS && !hkey.is_null() {
            Some(Self(hkey))
        } else {
            None
        }
    }

    fn create_write(root: HKEY, subkey: &str) -> SysResult<Self> {
        let wide = to_wide_nul(subkey);
        let mut hkey: HKEY = ptr::null_mut();
        let rc = unsafe {
            RegCreateKeyExW(
                root,
                wide.as_ptr(),
                0,
                ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE | KEY_WOW64_64KEY,
                ptr::null(),
                &mut hkey,
                ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS || hkey.is_null() {
            return Err(SysError::Win32 {
                api: "RegCreateKeyExW(StartupApproved)",
                code: rc,
            });
        }
        Ok(Self(hkey))
    }

    #[inline]
    fn as_raw(&self) -> HKEY {
        self.0
    }
}

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

/// Registry or Startup folder scope owning a Windows startup entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StartupScope {
    HkcuRun,
    HklmRun,
    HklmRun32,
    UserStartupFolder,
    CommonStartupFolder,
}

impl StartupScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HkcuRun => "hkcu_run",
            Self::HklmRun => "hklm_run",
            Self::HklmRun32 => "hklm_run32",
            Self::UserStartupFolder => "user_folder",
            Self::CommonStartupFolder => "common_folder",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "hkcu_run" => Some(Self::HkcuRun),
            "hklm_run" => Some(Self::HklmRun),
            "hklm_run32" => Some(Self::HklmRun32),
            "user_folder" => Some(Self::UserStartupFolder),
            "common_folder" => Some(Self::CommonStartupFolder),
            _ => None,
        }
    }

    pub const fn display_location(self) -> &'static str {
        match self {
            Self::HkcuRun => "HKCU\\Run",
            Self::HklmRun => "HKLM\\Run",
            Self::HklmRun32 => "HKLM\\Run (32-bit)",
            Self::UserStartupFolder => "User Startup",
            Self::CommonStartupFolder => "Common Startup",
        }
    }

    const fn approved_key(self) -> (HKEY, &'static str) {
        match self {
            Self::HkcuRun => (HKEY_CURRENT_USER, APPROVED_RUN_SUBKEY),
            Self::HklmRun => (HKEY_LOCAL_MACHINE, APPROVED_RUN_SUBKEY),
            Self::HklmRun32 => (HKEY_LOCAL_MACHINE, APPROVED_RUN32_SUBKEY),
            Self::UserStartupFolder => (HKEY_CURRENT_USER, APPROVED_FOLDER_SUBKEY),
            Self::CommonStartupFolder => (HKEY_LOCAL_MACHINE, APPROVED_FOLDER_SUBKEY),
        }
    }
}

/// Single Windows startup application discovered from Registry or Startup folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawStartupEntry {
    pub name: String,
    pub command: String,
    pub scope: StartupScope,
    pub enabled: bool,
    pub impact_hint: &'static str,
}

/// Decodes Windows 10/11 `StartupApproved` `REG_BINARY` bytes (`byte[0]` even = enabled, odd = disabled).
pub fn parse_startup_approved_enabled(bytes: &[u8]) -> bool {
    match bytes.first().copied() {
        // Windows marks enabled entries with 0x02/0x06 and disabled entries with 0x03/0x07 (odd LSB).
        Some(flag) => (flag & 1) == 0,
        None => true,
    }
}

/// Heuristic startup impact label (explicitly estimated from executable kind/flags, not SRUM telemetry).
pub fn estimate_startup_impact(name: &str, command: &str) -> &'static str {
    let low_cmd = command.to_ascii_lowercase();
    let low_name = name.to_ascii_lowercase();
    if low_cmd.contains("electron")
        || low_cmd.contains("discord")
        || low_cmd.contains("teams")
        || low_cmd.contains("steam")
        || low_cmd.contains("docker")
        || low_cmd.contains("onedrive")
        || low_cmd.contains("chrome")
        || low_cmd.contains("msedge")
        || low_cmd.contains("spotify")
        || low_cmd.contains("adobe")
        || low_name.contains("updater")
    {
        "High"
    } else if low_cmd.contains("rundll32")
        || low_cmd.contains("tray")
        || low_cmd.contains("helper")
        || low_cmd.contains("taskgov")
        || low_cmd.contains("audio")
    {
        "Low"
    } else {
        "Medium"
    }
}

fn read_approved_map(root: HKEY, subkey: &str) -> HashMap<String, bool> {
    let mut map = HashMap::new();
    let Some(key) = OwnedRegKey::open_read(root, subkey) else {
        return map;
    };
    let mut name_buf = [0u16; 260];
    let mut data_buf = [0u8; 64];
    for idx in 0..512u32 {
        let mut name_len = name_buf.len() as u32;
        let mut data_len = data_buf.len() as u32;
        let mut val_type: u32 = 0;
        let rc = unsafe {
            RegEnumValueW(
                key.as_raw(),
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                ptr::null_mut(),
                &mut val_type,
                data_buf.as_mut_ptr(),
                &mut data_len,
            )
        };
        if rc == ERROR_NO_MORE_ITEMS {
            break;
        }
        if rc != ERROR_SUCCESS || val_type != REG_BINARY {
            continue;
        }
        let name = String::from_utf16_lossy(&name_buf[..(name_len as usize).min(name_buf.len())]);
        let enabled =
            parse_startup_approved_enabled(&data_buf[..(data_len as usize).min(data_buf.len())]);
        map.insert(name.to_ascii_lowercase(), enabled);
    }
    map
}

fn read_run_key(
    root: HKEY,
    subkey: &str,
    scope: StartupScope,
    approved: &HashMap<String, bool>,
    out: &mut Vec<RawStartupEntry>,
) {
    let Some(key) = OwnedRegKey::open_read(root, subkey) else {
        return;
    };
    let mut name_buf = [0u16; 260];
    let mut data_buf = [0u8; 2048];
    for idx in 0..512u32 {
        let mut name_len = name_buf.len() as u32;
        let mut data_len = data_buf.len() as u32;
        let mut val_type: u32 = 0;
        let rc = unsafe {
            RegEnumValueW(
                key.as_raw(),
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                ptr::null_mut(),
                &mut val_type,
                data_buf.as_mut_ptr(),
                &mut data_len,
            )
        };
        if rc == ERROR_NO_MORE_ITEMS {
            break;
        }
        if rc != ERROR_SUCCESS || (val_type != REG_SZ && val_type != REG_EXPAND_SZ) {
            continue;
        }
        let name = String::from_utf16_lossy(&name_buf[..(name_len as usize).min(name_buf.len())]);
        if name.trim().is_empty() {
            continue;
        }
        let byte_len = (data_len as usize).min(data_buf.len()) & !1;
        let mut utf16 = Vec::with_capacity(byte_len / 2);
        for chunk in data_buf[..byte_len].chunks_exact(2) {
            let code = u16::from_le_bytes([chunk[0], chunk[1]]);
            if code == 0 {
                break;
            }
            utf16.push(code);
        }
        let command = String::from_utf16_lossy(&utf16);
        let enabled = approved
            .get(&name.to_ascii_lowercase())
            .copied()
            .unwrap_or(true);
        let impact_hint = estimate_startup_impact(&name, &command);
        out.push(RawStartupEntry {
            name,
            command,
            scope,
            enabled,
            impact_hint,
        });
    }
}

fn read_startup_folder(
    dir: PathBuf,
    scope: StartupScope,
    approved: &HashMap<String, bool>,
    out: &mut Vec<RawStartupEntry>,
) {
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten().take(128) {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if fname.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        let command = path.to_string_lossy().to_string();
        let enabled = approved
            .get(&fname.to_ascii_lowercase())
            .copied()
            .unwrap_or(true);
        let impact_hint = estimate_startup_impact(fname, &command);
        out.push(RawStartupEntry {
            name: fname.to_string(),
            command,
            scope,
            enabled,
            impact_hint,
        });
    }
}

/// Enumerates all Windows startup items from Registry `Run`/`Run32` and Startup folders.
pub fn enumerate_startup_apps() -> Vec<RawStartupEntry> {
    let mut out = Vec::with_capacity(32);

    let hkcu_run_app = read_approved_map(HKEY_CURRENT_USER, APPROVED_RUN_SUBKEY);
    read_run_key(
        HKEY_CURRENT_USER,
        RUN_SUBKEY,
        StartupScope::HkcuRun,
        &hkcu_run_app,
        &mut out,
    );

    let hklm_run_app = read_approved_map(HKEY_LOCAL_MACHINE, APPROVED_RUN_SUBKEY);
    read_run_key(
        HKEY_LOCAL_MACHINE,
        RUN_SUBKEY,
        StartupScope::HklmRun,
        &hklm_run_app,
        &mut out,
    );

    let hklm_run32_app = read_approved_map(HKEY_LOCAL_MACHINE, APPROVED_RUN32_SUBKEY);
    read_run_key(
        HKEY_LOCAL_MACHINE,
        RUN32_SUBKEY,
        StartupScope::HklmRun32,
        &hklm_run32_app,
        &mut out,
    );

    if let Some(appdata) = std::env::var_os("APPDATA") {
        let user_dir = PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Startup");
        let user_app = read_approved_map(HKEY_CURRENT_USER, APPROVED_FOLDER_SUBKEY);
        read_startup_folder(
            user_dir,
            StartupScope::UserStartupFolder,
            &user_app,
            &mut out,
        );
    }

    if let Some(progdata) = std::env::var_os("ProgramData") {
        let common_dir = PathBuf::from(progdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Startup");
        let common_app = read_approved_map(HKEY_LOCAL_MACHINE, APPROVED_FOLDER_SUBKEY);
        read_startup_folder(
            common_dir,
            StartupScope::CommonStartupFolder,
            &common_app,
            &mut out,
        );
    }

    out.sort_by(|a, b| {
        b.enabled
            .cmp(&a.enabled)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.scope.as_str().cmp(b.scope.as_str()))
    });
    out
}

/// Toggles a Windows startup entry by writing the standard 12-byte `StartupApproved` binary flag.
///
/// Modifying `HKLM` scopes requires Administrator privileges and returns `ERROR_ACCESS_DENIED (5)`
/// cleanly when non-elevated.
pub fn set_startup_item_enabled(scope: StartupScope, name: &str, enabled: bool) -> SysResult<()> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 255
        || trimmed.chars().any(|c| c.is_control() || c == '\0')
    {
        return Err(SysError::Win32 {
            api: "set_startup_item_enabled(invalid_name)",
            code: 87,
        });
    }
    // Verify the target item actually exists in `scope` before writing `StartupApproved`.
    let exists = enumerate_startup_apps()
        .iter()
        .any(|e| e.scope == scope && e.name.eq_ignore_ascii_case(trimmed));
    if !exists {
        return Err(SysError::Win32 {
            api: "set_startup_item_enabled(not_found)",
            code: 2,
        });
    }
    let (root, subkey) = scope.approved_key();
    let key = OwnedRegKey::create_write(root, subkey)?;
    let mut blob = [0u8; 12];
    if enabled {
        blob[0] = 0x02;
    } else {
        blob[0] = 0x03;
        const UNIX_TO_FILETIME_100NS: u64 = 116_444_736_000_000_000;
        let ft = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| ((d.as_nanos() / 100) as u64).saturating_add(UNIX_TO_FILETIME_100NS))
            .unwrap_or(UNIX_TO_FILETIME_100NS);
        blob[4..12].copy_from_slice(&ft.to_le_bytes());
    }
    let name_w = to_wide_nul(trimmed);
    let rc = unsafe {
        RegSetValueExW(
            key.as_raw(),
            name_w.as_ptr(),
            0,
            REG_BINARY,
            blob.as_ptr(),
            blob.len() as u32,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(SysError::Win32 {
            api: "RegSetValueExW(StartupApproved)",
            code: rc,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_approved_flag_decoding_matches_windows_task_manager() {
        assert!(parse_startup_approved_enabled(&[]));
        assert!(parse_startup_approved_enabled(&[
            0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ]));
        assert!(parse_startup_approved_enabled(&[0x06, 0, 0, 0]));
        assert!(!parse_startup_approved_enabled(&[
            0x03, 0, 0, 0, 1, 2, 3, 4
        ]));
        assert!(!parse_startup_approved_enabled(&[0x07, 0, 0, 0]));
    }

    #[test]
    fn startup_enumeration_succeeds_and_invalid_name_rejected() {
        let _items = enumerate_startup_apps();
        let err = set_startup_item_enabled(StartupScope::HkcuRun, "bad\0name", true)
            .expect_err("control char name must be rejected");
        assert!(matches!(err, SysError::Win32 { code: 87, .. }));
    }
}
