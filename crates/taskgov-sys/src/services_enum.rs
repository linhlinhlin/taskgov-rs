//! Native Windows Service Control Manager (SCM) enumeration and safe Start/Stop/Restart control.
//!
//! All SCM handles are RAII-wrapped (`OwnedScHandle`) and critical OS services are protected by
//! an explicit blocklist so operator controls cannot destabilize Windows.

use core::mem::size_of;
use core::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GetLastError, ERROR_MORE_DATA};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, EnumServicesStatusExW, OpenSCManagerW, OpenServiceW,
    QueryServiceStatusEx, StartServiceW, ENUM_SERVICE_STATUS_PROCESSW, SC_ENUM_PROCESS_INFO,
    SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SC_STATUS_PROCESS_INFO,
    SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_START_PENDING, SERVICE_STATE_ALL, SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP,
    SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_WIN32,
};

use crate::service::ServiceState;
use crate::{SysError, SysResult};

const MAX_SCM_ENUM_BYTES: usize = 8 * 1024 * 1024;

const CRITICAL_PROTECTED_SERVICES: &[&str] = &[
    "rpcss",
    "rpceptmapper",
    "dcomlaunch",
    "lsm",
    "samss",
    "windefend",
    "sense",
    "eventlog",
    "plugplay",
    "bfe",
    "mpssvc",
    "power",
    "profsvc",
    "usermanager",
    "brokerinfrastructure",
    "coremessagingregistrar",
    "cryptsvc",
    "securityhealthservice",
    "dhcp",
    "dnscache",
    "nsi",
    "taskgovrs",
    "appinfo",
    "schedule",
    "winmgmt",
    "systemeventsbroker",
    "staterepository",
    "gpsvc",
    "wdnissvc",
    "mdcoresvc",
    "vaultsvc",
];

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

fn wide_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while len < 1024 && *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(core::slice::from_raw_parts(ptr, len))
    }
}

struct OwnedScHandle(SC_HANDLE);

impl OwnedScHandle {
    fn new(raw: SC_HANDLE, api: &'static str) -> SysResult<Self> {
        if raw.is_null() {
            return Err(SysError::Win32 {
                api,
                code: unsafe { GetLastError() },
            });
        }
        Ok(Self(raw))
    }

    #[inline]
    fn as_raw(&self) -> SC_HANDLE {
        self.0
    }
}

impl Drop for OwnedScHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

fn map_service_state(raw: u32) -> ServiceState {
    match raw {
        SERVICE_STOPPED => ServiceState::Stopped,
        SERVICE_START_PENDING => ServiceState::StartPending,
        SERVICE_STOP_PENDING => ServiceState::StopPending,
        SERVICE_RUNNING => ServiceState::Running,
        other => ServiceState::Other(other),
    }
}

/// Snapshot row for a single Win32 Windows Service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawServiceEntry {
    pub service_name: String,
    pub display_name: String,
    pub state: ServiceState,
    pub pid: Option<u32>,
    pub can_stop: bool,
}

/// Explicit operator action on a Windows Service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceControlAction {
    Start,
    Stop,
    Restart,
}

impl ServiceControlAction {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "start" => Some(Self::Start),
            "stop" => Some(Self::Stop),
            "restart" => Some(Self::Restart),
            _ => None,
        }
    }
}

/// Returns `true` if stopping/restarting `service_name` is blocked by TaskGov's OS safety barrier.
pub fn is_protected_windows_service(service_name: &str) -> bool {
    let low = service_name.trim().to_ascii_lowercase();
    CRITICAL_PROTECTED_SERVICES.contains(&low.as_str())
}

/// Enumerates all Win32 Windows Services using `EnumServicesStatusExW(SC_ENUM_PROCESS_INFO)`.
/// Works under standard non-elevated accounts (`SC_MANAGER_ENUMERATE_SERVICE`).
pub fn enumerate_windows_services() -> SysResult<Vec<RawServiceEntry>> {
    let scm = OwnedScHandle::new(
        unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_ENUMERATE_SERVICE) },
        "OpenSCManagerW(ENUMERATE)",
    )?;

    let mut needed: u32 = 0;
    let mut returned: u32 = 0;
    let mut resume: u32 = 0;
    let _ = unsafe {
        EnumServicesStatusExW(
            scm.as_raw(),
            SC_ENUM_PROCESS_INFO,
            SERVICE_WIN32,
            SERVICE_STATE_ALL,
            ptr::null_mut(),
            0,
            &mut needed,
            &mut returned,
            &mut resume,
            ptr::null(),
        )
    };
    let mut buf_size = (needed as usize).saturating_add(16 * 1024).max(64 * 1024);
    if buf_size > MAX_SCM_ENUM_BYTES {
        return Err(SysError::BufferLimitExceeded {
            api: "EnumServicesStatusExW",
            requested: buf_size,
            max: MAX_SCM_ENUM_BYTES,
        });
    }
    let mut buf = vec![0u8; buf_size];

    for _ in 0..3 {
        needed = 0;
        returned = 0;
        resume = 0;
        let ok = unsafe {
            EnumServicesStatusExW(
                scm.as_raw(),
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut needed,
                &mut returned,
                &mut resume,
                ptr::null(),
            )
        };
        if ok != 0 {
            let max_count = buf.len() / size_of::<ENUM_SERVICE_STATUS_PROCESSW>();
            let count = (returned as usize).min(max_count);
            let entries_ptr = buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW;
            let mut out = Vec::with_capacity(count);
            for i in 0..count {
                let item = unsafe { core::ptr::read_unaligned(entries_ptr.add(i)) };
                let service_name = wide_ptr_to_string(item.lpServiceName);
                let display_name = wide_ptr_to_string(item.lpDisplayName);
                let st = item.ServiceStatusProcess;
                let pid = if st.dwProcessId > 0 {
                    Some(st.dwProcessId)
                } else {
                    None
                };
                out.push(RawServiceEntry {
                    service_name,
                    display_name,
                    state: map_service_state(st.dwCurrentState),
                    pid,
                    can_stop: (st.dwControlsAccepted & 0x0000_0001) != 0,
                });
            }
            out.sort_by(|a, b| {
                let ar = u8::from(a.state == ServiceState::Running);
                let br = u8::from(b.state == ServiceState::Running);
                br.cmp(&ar).then_with(|| {
                    a.service_name
                        .to_ascii_lowercase()
                        .cmp(&b.service_name.to_ascii_lowercase())
                })
            });
            return Ok(out);
        }
        let code = unsafe { GetLastError() };
        if code == ERROR_MORE_DATA {
            buf_size = buf
                .len()
                .saturating_add(needed as usize)
                .saturating_add(16 * 1024);
            if buf_size > MAX_SCM_ENUM_BYTES {
                return Err(SysError::BufferLimitExceeded {
                    api: "EnumServicesStatusExW",
                    requested: buf_size,
                    max: MAX_SCM_ENUM_BYTES,
                });
            }
            buf.resize(buf_size, 0);
            continue;
        }
        return Err(SysError::Win32 {
            api: "EnumServicesStatusExW",
            code,
        });
    }

    Err(SysError::Win32 {
        api: "EnumServicesStatusExW",
        code: ERROR_MORE_DATA,
    })
}

fn query_live_state(svc: &OwnedScHandle) -> SysResult<ServiceState> {
    let mut ssp: SERVICE_STATUS_PROCESS = unsafe { core::mem::zeroed() };
    let mut needed: u32 = 0;
    let ok = unsafe {
        QueryServiceStatusEx(
            svc.as_raw(),
            SC_STATUS_PROCESS_INFO,
            (&mut ssp as *mut SERVICE_STATUS_PROCESS) as *mut u8,
            size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "QueryServiceStatusEx",
            code: unsafe { GetLastError() },
        });
    }
    Ok(map_service_state(ssp.dwCurrentState))
}

fn wait_for_service_state(
    svc: &OwnedScHandle,
    target: ServiceState,
    timeout_ms: u64,
) -> ServiceState {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last = query_live_state(svc).unwrap_or(ServiceState::Other(0));
    while last != target && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(120));
        last = query_live_state(svc).unwrap_or(last);
    }
    last
}

/// Starts, stops, or restarts a non-protected Windows Service.
/// Returns `ERROR_ACCESS_DENIED (5)` cleanly when invoked without Administrator privileges.
pub fn control_windows_service(
    service_name: &str,
    action: ServiceControlAction,
) -> SysResult<ServiceState> {
    let trimmed = service_name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed
            .chars()
            .any(|c| c.is_control() || c == '\\' || c == '/' || c == '\0')
    {
        return Err(SysError::Win32 {
            api: "control_windows_service(invalid_name)",
            code: 87,
        });
    }
    if action != ServiceControlAction::Start && is_protected_windows_service(trimmed) {
        return Err(SysError::Win32 {
            api: "control_windows_service(protected_os_service)",
            code: 5,
        });
    }

    let scm = OwnedScHandle::new(
        unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) },
        "OpenSCManagerW(CONNECT)",
    )?;
    let access = match action {
        ServiceControlAction::Start => SERVICE_START | SERVICE_QUERY_STATUS,
        ServiceControlAction::Stop => SERVICE_STOP | SERVICE_QUERY_STATUS,
        ServiceControlAction::Restart => SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS,
    };
    let name_w = to_wide_nul(trimmed);
    let svc = OwnedScHandle::new(
        unsafe { OpenServiceW(scm.as_raw(), name_w.as_ptr(), access) },
        "OpenServiceW",
    )?;

    match action {
        ServiceControlAction::Start => {
            let ok = unsafe { StartServiceW(svc.as_raw(), 0, ptr::null()) };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                // ERROR_SERVICE_ALREADY_RUNNING (1056) is idempotent success.
                if code != 1056 {
                    return Err(SysError::Win32 {
                        api: "StartServiceW",
                        code,
                    });
                }
            }
            Ok(wait_for_service_state(&svc, ServiceState::Running, 4_000))
        }
        ServiceControlAction::Stop => {
            let mut status: SERVICE_STATUS = unsafe { core::mem::zeroed() };
            let ok = unsafe { ControlService(svc.as_raw(), SERVICE_CONTROL_STOP, &mut status) };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                // ERROR_SERVICE_NOT_ACTIVE (1062) is idempotent success.
                if code != 1062 {
                    return Err(SysError::Win32 {
                        api: "ControlService(STOP)",
                        code,
                    });
                }
            }
            Ok(wait_for_service_state(&svc, ServiceState::Stopped, 4_000))
        }
        ServiceControlAction::Restart => {
            let mut status: SERVICE_STATUS = unsafe { core::mem::zeroed() };
            let ok_stop =
                unsafe { ControlService(svc.as_raw(), SERVICE_CONTROL_STOP, &mut status) };
            if ok_stop == 0 {
                let code = unsafe { GetLastError() };
                // Only ERROR_SERVICE_NOT_ACTIVE (1062) is acceptable as already-stopped.
                if code != 1062 {
                    return Err(SysError::Win32 {
                        api: "ControlService(STOP_FOR_RESTART)",
                        code,
                    });
                }
            }
            let stopped = wait_for_service_state(&svc, ServiceState::Stopped, 4_000);
            if stopped != ServiceState::Stopped {
                return Err(SysError::Win32 {
                    api: "ControlService(RESTART_STOP_TIMEOUT)",
                    code: 1460,
                });
            }
            let ok = unsafe { StartServiceW(svc.as_raw(), 0, ptr::null()) };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                if code != 1056 {
                    return Err(SysError::Win32 {
                        api: "StartServiceW(Restart)",
                        code,
                    });
                }
            }
            Ok(wait_for_service_state(&svc, ServiceState::Running, 4_000))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_live_windows_services_and_blocks_protected_stop() {
        let services = enumerate_windows_services().expect("SCM enumeration must succeed");
        assert!(
            services.len() >= 20,
            "expected >= 20 Windows services, got {}",
            services.len()
        );
        assert!(is_protected_windows_service("RpcSs"));
        assert!(is_protected_windows_service("WinDefend"));
        let err = control_windows_service("RpcSs", ServiceControlAction::Stop)
            .expect_err("stopping RpcSs must be blocked");
        assert!(err.is_access_denied());
    }
}
