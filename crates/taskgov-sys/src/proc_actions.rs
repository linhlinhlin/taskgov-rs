//! Zero-TOCTOU operator process actions: CPU Affinity control and on-demand `dbghelp.dll` MiniDump.
//!
//! `dbghelp.dll` is loaded dynamically only for the duration of a dump call and freed immediately
//! via RAII (`OwnedLibrary`), incurring strictly `0 B` steady-state RAM overhead.

use core::ffi::c_void;
use core::ptr;
use std::fs::OpenOptions;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{FreeLibrary, GetLastError, BOOL, HANDLE, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows_sys::Win32::System::Threading::{
    GetProcessAffinityMask, SetProcessAffinityMask, PROCESS_DUP_HANDLE, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_VM_READ,
};

use crate::actuator::VerifiedProcessHandle;
use crate::{SysError, SysResult};

type MiniDumpWriteDumpFn = unsafe extern "system" fn(
    hprocess: HANDLE,
    processid: u32,
    hfile: HANDLE,
    dumptype: u32,
    exceptionparam: *const c_void,
    userstreamparam: *const c_void,
    callbackparam: *const c_void,
) -> BOOL;

const MINIDUMP_NORMAL: u32 = 0x0000_0000;

struct OwnedLibrary(HMODULE);

impl OwnedLibrary {
    /// Loads a Windows system DLL strictly from `%SystemRoot%\System32`
    /// (`LOAD_LIBRARY_SEARCH_SYSTEM32`), defeating DLL search-order hijacking (CWE-427).
    fn load_system32(dll_name: &str) -> SysResult<Self> {
        let wide: Vec<u16> = dll_name.encode_utf16().chain(core::iter::once(0)).collect();
        let raw =
            unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if raw.is_null() {
            return Err(SysError::Win32 {
                api: "LoadLibraryExW(SYSTEM32\\dbghelp.dll)",
                code: unsafe { GetLastError() },
            });
        }
        Ok(Self(raw))
    }

    #[inline]
    fn as_raw(&self) -> HMODULE {
        self.0
    }
}

impl Drop for OwnedLibrary {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = FreeLibrary(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

/// Sanitizes a process name for safe single-segment dump filenames (`A-Za-z0-9_-`, max 40 chars).
pub fn sanitize_dump_stem(process_name: &str) -> String {
    let base = process_name.trim().rsplit(['\\', '/']).next().unwrap_or("");
    let mut out = String::with_capacity(32);
    for ch in base.chars() {
        if out.len() >= 40 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else if ch == '.' {
            break;
        }
    }
    if out.is_empty() {
        "process".to_string()
    } else {
        out
    }
}

/// Queries live `(process_affinity_mask, system_affinity_mask)` for a Zero-TOCTOU verified process.
pub fn query_verified_affinity_masks(pid: u32, expected_ct: i64) -> SysResult<(usize, usize)> {
    let vh =
        VerifiedProcessHandle::open_verified(pid, expected_ct, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut proc_mask: usize = 0;
    let mut sys_mask: usize = 0;
    let ok = unsafe { GetProcessAffinityMask(vh.raw_handle(), &mut proc_mask, &mut sys_mask) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetProcessAffinityMask",
            code: unsafe { GetLastError() },
        });
    }
    Ok((proc_mask, sys_mask))
}

/// Sets a process's CPU affinity mask on a Zero-TOCTOU verified handle while strictly refusing
/// kernel/self/Realtime processes and empty masks. Returns `(previous_mask, applied_mask)`.
pub fn set_verified_affinity_mask_non_realtime(
    pid: u32,
    expected_ct: i64,
    requested_mask: usize,
) -> SysResult<(usize, usize)> {
    if pid <= 4 || pid == std::process::id() {
        return Err(SysError::Win32 {
            api: "set_verified_affinity_mask(protected)",
            code: 5,
        });
    }
    if expected_ct <= 0 {
        return Err(SysError::IdentityMismatch {
            pid,
            expected_creation_time: expected_ct,
            actual_creation_time: 0,
        });
    }
    if requested_mask == 0 {
        return Err(SysError::Win32 {
            api: "SetProcessAffinityMask(empty_mask)",
            code: 87,
        });
    }

    let vh = VerifiedProcessHandle::open_verified(
        pid,
        expected_ct,
        PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
    )?;
    if vh.is_realtime()? {
        return Err(SysError::Win32 {
            api: "set_verified_affinity_mask(realtime_protected)",
            code: 5,
        });
    }
    let mut prev_mask: usize = 0;
    let mut sys_mask: usize = 0;
    let ok_get = unsafe { GetProcessAffinityMask(vh.raw_handle(), &mut prev_mask, &mut sys_mask) };
    if ok_get == 0 {
        return Err(SysError::Win32 {
            api: "GetProcessAffinityMask",
            code: unsafe { GetLastError() },
        });
    }
    let clamped = requested_mask & sys_mask;
    if clamped == 0 {
        return Err(SysError::Win32 {
            api: "SetProcessAffinityMask(mask_outside_system)",
            code: 87,
        });
    }
    let ok_set = unsafe { SetProcessAffinityMask(vh.raw_handle(), clamped) };
    if ok_set == 0 {
        return Err(SysError::Win32 {
            api: "SetProcessAffinityMask",
            code: unsafe { GetLastError() },
        });
    }
    Ok((prev_mask, clamped))
}

/// Writes a Windows `MiniDumpNormal` crash/diagnostic dump for a Zero-TOCTOU verified non-kernel
/// process into `%TEMP%\TaskGov-Dumps\<name>_pid<pid>_<unix_ms>.dmp`.
pub fn write_verified_minidump(
    pid: u32,
    expected_ct: i64,
    process_name: &str,
) -> SysResult<(PathBuf, u64)> {
    if pid <= 4 || pid == std::process::id() {
        return Err(SysError::Win32 {
            api: "write_verified_minidump(protected)",
            code: 5,
        });
    }
    if expected_ct <= 0 {
        return Err(SysError::IdentityMismatch {
            pid,
            expected_creation_time: expected_ct,
            actual_creation_time: 0,
        });
    }

    let vh = VerifiedProcessHandle::open_verified(
        pid,
        expected_ct,
        PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_DUP_HANDLE,
    )?;

    let dbghelp = OwnedLibrary::load_system32("dbghelp.dll")?;
    let proc_addr =
        unsafe { GetProcAddress(dbghelp.as_raw(), c"MiniDumpWriteDump".as_ptr().cast()) };
    let Some(sym) = proc_addr else {
        return Err(SysError::Win32 {
            api: "GetProcAddress(MiniDumpWriteDump)",
            code: unsafe { GetLastError() },
        });
    };
    let minidump_fn: MiniDumpWriteDumpFn = unsafe { core::mem::transmute(sym) };

    let dump_dir = std::env::temp_dir().join("TaskGov-Dumps");
    std::fs::create_dir_all(&dump_dir).map_err(|_| SysError::Win32 {
        api: "create_dir_all(TaskGov-Dumps)",
        code: 5,
    })?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let stem = sanitize_dump_stem(process_name);
    let (dump_path, file) = {
        let mut created = None;
        for attempt in 0u32..16 {
            let candidate = if attempt == 0 {
                dump_dir.join(format!("{stem}_pid{pid}_{ts}.dmp"))
            } else {
                dump_dir.join(format!("{stem}_pid{pid}_{ts}_{attempt}.dmp"))
            };
            match OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&candidate)
            {
                Ok(f) => {
                    created = Some((candidate, f));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => {
                    return Err(SysError::Win32 {
                        api: "OpenOptions::create_new(minidump)",
                        code: 5,
                    });
                }
            }
        }
        created.ok_or(SysError::Win32 {
            api: "OpenOptions::create_new(minidump_collision)",
            code: 80,
        })?
    };

    let ok = unsafe {
        minidump_fn(
            vh.raw_handle(),
            pid,
            file.as_raw_handle() as HANDLE,
            MINIDUMP_NORMAL,
            ptr::null(),
            ptr::null(),
            ptr::null(),
        )
    };
    let bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
    drop(file);
    if ok == 0 {
        let code = unsafe { GetLastError() };
        let _ = std::fs::remove_file(&dump_path);
        return Err(SysError::Win32 {
            api: "MiniDumpWriteDump",
            code,
        });
    }
    Ok((dump_path, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actuator::query_process_creation_time;
    use std::process::{Command, Stdio};

    #[test]
    fn dump_stem_and_guards_block_unsafe_targets() {
        assert_eq!(sanitize_dump_stem("chrome.exe"), "chrome");
        assert_eq!(sanitize_dump_stem("..\\evil/bad?.exe"), "bad");
        assert_eq!(sanitize_dump_stem("..."), "process");

        let e_self = set_verified_affinity_mask_non_realtime(std::process::id(), 123, 1)
            .expect_err("self affinity mutation must be refused");
        assert!(e_self.is_access_denied());

        let e_zero = write_verified_minidump(4, 123, "System")
            .expect_err("kernel PID 4 dump must be refused");
        assert!(e_zero.is_access_denied());
    }

    #[test]
    fn verified_affinity_mask_roundtrips_on_ephemeral_child() {
        let mut child = Command::new("cmd.exe")
            .args(["/C", "ping -n 6 127.0.0.1 >nul"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn child");
        let pid = child.id();
        let ct = query_process_creation_time(pid).expect("child creation time");
        let (orig, sys) = query_verified_affinity_masks(pid, ct).expect("query masks");
        let single_bit = 1usize << sys.trailing_zeros();
        let (prev, applied) =
            set_verified_affinity_mask_non_realtime(pid, ct, single_bit).expect("set affinity");
        assert_eq!(prev, orig);
        assert_eq!(applied, single_bit);
        let (_, restored) =
            set_verified_affinity_mask_non_realtime(pid, ct, orig).expect("restore affinity");
        assert_eq!(restored, orig);
        let _ = child.kill();
        let _ = child.wait();
    }
}
