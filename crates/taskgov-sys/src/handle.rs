//! RAII wrapper for Win32 `HANDLE` and privilege elevation helpers.

use core::ptr;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_NOT_ALL_ASSIGNED, HANDLE, INVALID_HANDLE_VALUE, LUID,
};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_DEBUG_NAME,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken};

use crate::{SysError, SysResult};

/// Owned Win32 kernel `HANDLE` that automatically calls `CloseHandle` on `Drop`.
#[must_use = "OwnedHandle closes the underlying Win32 HANDLE when dropped"]
#[derive(Debug)]
pub struct OwnedHandle {
    raw: HANDLE,
}

// SAFETY: Win32 kernel handles (process, token, waitable timer, named pipe, mutex) are
// process-wide kernel object table indices rather than thread-local pointers, so transferring
// unique ownership of an `OwnedHandle` to another thread is sound.
unsafe impl Send for OwnedHandle {}

impl OwnedHandle {
    /// Wraps a raw Win32 handle if it is valid (non-null and not `INVALID_HANDLE_VALUE`).
    pub fn new(raw: HANDLE, api: &'static str) -> SysResult<Self> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            let code = unsafe { GetLastError() };
            if code != 0 {
                return Err(SysError::Win32 { api, code });
            }
            return Err(SysError::InvalidHandle { api });
        }
        Ok(Self { raw })
    }

    /// Opens a process handle with the requested access rights, wrapped in RAII.
    pub fn open_process(pid: u32, desired_access: u32) -> SysResult<Self> {
        let raw = unsafe { OpenProcess(desired_access, 0, pid) };
        Self::new(raw, "OpenProcess")
    }

    /// Returns the raw underlying handle for FFI calls without transferring ownership.
    #[inline]
    pub fn as_raw(&self) -> HANDLE {
        self.raw
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() && self.raw != INVALID_HANDLE_VALUE {
            unsafe {
                let _ = CloseHandle(self.raw);
            }
            self.raw = ptr::null_mut();
        }
    }
}

/// Attempts to enable `SeDebugPrivilege` for the current process token.
///
/// Returns `Ok(true)` if the privilege was granted, `Ok(false)` if the current
/// account lacks `SeDebugPrivilege` (non-elevated user), or `Err` on unexpected API failure.
pub fn enable_debug_privilege() -> SysResult<bool> {
    let mut token_raw: HANDLE = ptr::null_mut();
    let ok = unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token_raw,
        )
    };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "OpenProcessToken",
            code: unsafe { GetLastError() },
        });
    }
    // Automatically closed on scope exit.
    let token = OwnedHandle::new(token_raw, "OpenProcessToken")?;

    let mut luid = LUID {
        LowPart: 0,
        HighPart: 0,
    };
    let ok = unsafe { LookupPrivilegeValueW(ptr::null(), SE_DEBUG_NAME, &mut luid) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "LookupPrivilegeValueW",
            code: unsafe { GetLastError() },
        });
    }

    let tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };

    let ok = unsafe {
        AdjustTokenPrivileges(
            token.as_raw(),
            0,
            &tp,
            core::mem::size_of::<TOKEN_PRIVILEGES>() as u32,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "AdjustTokenPrivileges",
            code: unsafe { GetLastError() },
        });
    }

    let last_err = unsafe { GetLastError() };
    Ok(last_err != ERROR_NOT_ALL_ASSIGNED)
}
