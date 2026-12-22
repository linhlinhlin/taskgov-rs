//! Native Windows Service Control Manager (SCM) lifecycle wrapper for 24/7 operation.
//!
//! Uses RAII (`OwnedScHandle` -> `CloseServiceHandle`) so service registration, status
//! queries, and dispatcher execution never leak SCM handles.

use core::ffi::c_void;
use core::mem::size_of;
use core::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{GetLastError, BOOL, NO_ERROR};
use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW,
    QueryServiceStatusEx, RegisterServiceCtrlHandlerExW, SetServiceStatus,
    StartServiceCtrlDispatcherW, SC_HANDLE, SC_MANAGER_CONNECT, SC_MANAGER_CREATE_SERVICE,
    SC_STATUS_PROCESS_INFO, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS,
    SERVICE_AUTO_START, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_DEMAND_START,
    SERVICE_ERROR_NORMAL, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START_PENDING,
    SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STATUS_PROCESS, SERVICE_STOPPED,
    SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};

use crate::{SysError, SysResult};

pub const DEFAULT_SERVICE_NAME: &str = "TaskGovRS";
pub const DEFAULT_SERVICE_DISPLAY: &str = "TaskGov-RS Proactive Resource Governor";

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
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

/// Reported SCM status of an installed Windows Service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    NotInstalled,
    Stopped,
    StartPending,
    StopPending,
    Running,
    Other(u32),
}

impl ServiceState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotInstalled => "NotInstalled",
            Self::Stopped => "Stopped",
            Self::StartPending => "StartPending",
            Self::StopPending => "StopPending",
            Self::Running => "Running",
            Self::Other(_) => "Other",
        }
    }
}

/// Queries the Windows Service Control Manager for `service_name`'s current state.
/// Works under standard non-elevated user accounts via `SC_MANAGER_CONNECT | SERVICE_QUERY_STATUS`.
pub fn query_service_status(service_name: &str) -> SysResult<(ServiceState, Option<u32>)> {
    let scm = OwnedScHandle::new(
        unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) },
        "OpenSCManagerW(CONNECT)",
    )?;
    let name_w = to_wide_nul(service_name);
    let svc_raw = unsafe { OpenServiceW(scm.as_raw(), name_w.as_ptr(), SERVICE_QUERY_STATUS) };
    if svc_raw.is_null() {
        let code = unsafe { GetLastError() };
        const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;
        if code == ERROR_SERVICE_DOES_NOT_EXIST {
            return Ok((ServiceState::NotInstalled, None));
        }
        return Err(SysError::Win32 {
            api: "OpenServiceW(QUERY_STATUS)",
            code,
        });
    }
    let svc = OwnedScHandle(svc_raw);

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
    let state = match ssp.dwCurrentState {
        s if s == SERVICE_STOPPED => ServiceState::Stopped,
        s if s == SERVICE_START_PENDING => ServiceState::StartPending,
        s if s == SERVICE_STOP_PENDING => ServiceState::StopPending,
        s if s == SERVICE_RUNNING => ServiceState::Running,
        other => ServiceState::Other(other),
    };
    let pid = (ssp.dwProcessId != 0).then_some(ssp.dwProcessId);
    Ok((state, pid))
}

/// Registers a Windows Service entry in SCM pointing to `binary_command_line`.
/// Requires Administrator privileges (`ERROR_ACCESS_DENIED` otherwise).
pub fn install_service(
    service_name: &str,
    display_name: &str,
    binary_command_line: &str,
    auto_start: bool,
) -> SysResult<()> {
    let scm = OwnedScHandle::new(
        unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CREATE_SERVICE) },
        "OpenSCManagerW(CREATE_SERVICE)",
    )?;
    let name_w = to_wide_nul(service_name);
    let disp_w = to_wide_nul(display_name);
    let bin_w = to_wide_nul(binary_command_line);
    let start_type = if auto_start {
        SERVICE_AUTO_START
    } else {
        SERVICE_DEMAND_START
    };

    let _svc = OwnedScHandle::new(
        unsafe {
            CreateServiceW(
                scm.as_raw(),
                name_w.as_ptr(),
                disp_w.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                start_type,
                SERVICE_ERROR_NORMAL,
                bin_w.as_ptr(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
            )
        },
        "CreateServiceW",
    )?;
    Ok(())
}

/// Removes a registered Windows Service from SCM. Requires Administrator privileges.
pub fn uninstall_service(service_name: &str) -> SysResult<()> {
    let scm = OwnedScHandle::new(
        unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) },
        "OpenSCManagerW(CONNECT)",
    )?;
    let name_w = to_wide_nul(service_name);
    let svc = OwnedScHandle::new(
        unsafe { OpenServiceW(scm.as_raw(), name_w.as_ptr(), SERVICE_ALL_ACCESS) },
        "OpenServiceW(DELETE)",
    )?;
    let ok = unsafe { DeleteService(svc.as_raw()) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "DeleteService",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

/// Handle passed into a Windows Service runner so it reports `SERVICE_RUNNING` only AFTER
/// configuration, telemetry collector, and IPC listener have initialized cleanly.
#[derive(Debug, Clone, Copy)]
pub struct ServiceStatusReporter {
    handle: usize,
}

impl ServiceStatusReporter {
    /// Transitions SCM state from `SERVICE_START_PENDING` to `SERVICE_RUNNING`.
    pub fn report_running(&self) -> SysResult<()> {
        let raw = self.handle as SERVICE_STATUS_HANDLE;
        if raw.is_null() {
            return Err(SysError::InvalidHandle {
                api: "SetServiceStatus",
            });
        }
        let running = make_service_status(
            SERVICE_RUNNING,
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
            0,
            0,
        );
        let ok = unsafe { SetServiceStatus(raw, &running) };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "SetServiceStatus",
                code: unsafe { GetLastError() },
            });
        }
        Ok(())
    }
}

type ServiceMainRunner =
    Box<dyn FnOnce(&'static AtomicBool, ServiceStatusReporter) -> Result<(), String> + Send + 'static>;

static SERVICE_STOP_FLAG: AtomicBool = AtomicBool::new(false);
static CTRL_C_FLAG: AtomicBool = AtomicBool::new(false);
static SERVICE_STATUS_HANDLE_RAW: AtomicUsize = AtomicUsize::new(0);
static SERVICE_RUNNER: OnceLock<std::sync::Mutex<Option<(String, ServiceMainRunner)>>> =
    OnceLock::new();

unsafe extern "system" fn console_ctrl_handler(_ctrl_type: u32) -> BOOL {
    CTRL_C_FLAG.store(true, Ordering::SeqCst);
    1
}

/// Installs a Win32 console Ctrl+C / Ctrl+Break / Close handler that sets the returned
/// [`AtomicBool`] so CLI/console governor loops exit gracefully and restore OS state.
pub fn install_ctrl_c_flag() -> &'static AtomicBool {
    CTRL_C_FLAG.store(false, Ordering::SeqCst);
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), 1);
    }
    &CTRL_C_FLAG
}

unsafe extern "system" fn service_ctrl_handler(
    control: u32,
    _event_type: u32,
    _event_data: *mut c_void,
    _context: *mut c_void,
) -> u32 {
    if control == SERVICE_CONTROL_STOP || control == SERVICE_CONTROL_SHUTDOWN {
        SERVICE_STOP_FLAG.store(true, Ordering::SeqCst);
        let status_handle = SERVICE_STATUS_HANDLE_RAW.load(Ordering::Acquire) as SERVICE_STATUS_HANDLE;
        if !status_handle.is_null() {
            let status = make_service_status(SERVICE_STOP_PENDING, 0, 2_000, 0);
            let _ = SetServiceStatus(status_handle, &status);
        }
    }
    NO_ERROR
}

const fn make_service_status(
    state: u32,
    controls: u32,
    wait_hint_ms: u32,
    exit_code: u32,
) -> SERVICE_STATUS {
    SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: controls,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: wait_hint_ms,
    }
}

unsafe extern "system" fn service_main_entry(_argc: u32, _argv: *mut *mut u16) {
    let payload = SERVICE_RUNNER
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|mut g| g.take());
    let Some((name, runner)) = payload else {
        return;
    };

    let name_w = to_wide_nul(&name);
    let status_handle = RegisterServiceCtrlHandlerExW(
        name_w.as_ptr(),
        Some(service_ctrl_handler),
        ptr::null(),
    );
    if status_handle.is_null() {
        return;
    }
    SERVICE_STATUS_HANDLE_RAW.store(status_handle as usize, Ordering::Release);

    let starting = make_service_status(SERVICE_START_PENDING, 0, 3_000, 0);
    let _ = SetServiceStatus(status_handle, &starting);

    SERVICE_STOP_FLAG.store(false, Ordering::SeqCst);
    let reporter = ServiceStatusReporter {
        handle: status_handle as usize,
    };
    let exit_code = match runner(&SERVICE_STOP_FLAG, reporter) {
        Ok(()) => 0,
        Err(_) => 1066, // ERROR_SERVICE_SPECIFIC_ERROR
    };

    let stopped = make_service_status(SERVICE_STOPPED, 0, 0, exit_code);
    let _ = SetServiceStatus(status_handle, &stopped);
    SERVICE_STATUS_HANDLE_RAW.store(0, Ordering::Release);
}

/// Connects to Windows SCM via `StartServiceCtrlDispatcherW` and invokes `runner` with
/// a stop flag and [`ServiceStatusReporter`] so `SERVICE_RUNNING` is only announced after
/// initialization succeeds and initialization errors report a non-zero SCM exit code.
pub fn run_service_dispatcher<F>(service_name: &str, runner: F) -> SysResult<()>
where
    F: FnOnce(&'static AtomicBool, ServiceStatusReporter) -> Result<(), String> + Send + 'static,
{
    let slot = SERVICE_RUNNER.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some((service_name.to_string(), Box::new(runner)));
    }
    let mut name_w = to_wide_nul(service_name);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name_w.as_mut_ptr(),
            lpServiceProc: Some(service_main_entry),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: ptr::null_mut(),
            lpServiceProc: None,
        },
    ];
    let ok = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "StartServiceCtrlDispatcherW",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{query_service_status, ServiceState};

    #[test]
    fn query_nonexistent_service_reports_not_installed() {
        let (state, pid) =
            query_service_status("TaskGovRS_NonExistent_Probe_999").expect("query SCM");
        assert_eq!(state, ServiceState::NotInstalled);
        assert_eq!(pid, None);
    }
}
