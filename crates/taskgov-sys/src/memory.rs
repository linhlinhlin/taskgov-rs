//! System-wide memory, CPU times, and self-process KPI metrics (RSS, Peak RSS, Handles).

use core::mem::{size_of, zeroed};
use windows_sys::Win32::Foundation::{GetLastError, FILETIME};
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessHandleCount, GetProcessTimes, GetSystemTimes,
};

use crate::{SysError, SysResult};

/// Physical and virtual memory status from `GlobalMemoryStatusEx`.
#[derive(Debug, Clone, Copy)]
pub struct SystemMemoryRaw {
    pub memory_load_percent: u32,
    pub total_phys_bytes: u64,
    pub avail_phys_bytes: u64,
    pub total_pagefile_bytes: u64,
    pub avail_pagefile_bytes: u64,
}

/// System-wide CPU times in 100-nanosecond ticks from `GetSystemTimes`.
///
/// Note: on Windows, `kernel_100ns` *includes* `idle_100ns`.
#[derive(Debug, Clone, Copy)]
pub struct SystemTimesRaw {
    pub idle_100ns: u64,
    pub kernel_100ns: u64,
    pub user_100ns: u64,
}

/// Self-monitoring metrics for validating TaskGov-RS KPIs (<0.5-1% CPU, <35 MiB Peak RSS, 0 handle leaks).
#[derive(Debug, Clone, Copy)]
pub struct SelfProcessMetrics {
    pub working_set_bytes: u64,
    pub peak_working_set_bytes: u64,
    pub private_bytes: u64,
    pub handle_count: u32,
    pub cpu_time_100ns: u64,
}

#[inline]
fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

/// Queries physical RAM and commit limits via `GlobalMemoryStatusEx`.
pub fn query_system_memory() -> SysResult<SystemMemoryRaw> {
    let mut mem: MEMORYSTATUSEX = unsafe { zeroed() };
    mem.dwLength = size_of::<MEMORYSTATUSEX>() as u32;

    let ok = unsafe { GlobalMemoryStatusEx(&mut mem) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GlobalMemoryStatusEx",
            code: unsafe { GetLastError() },
        });
    }

    Ok(SystemMemoryRaw {
        memory_load_percent: mem.dwMemoryLoad,
        total_phys_bytes: mem.ullTotalPhys,
        avail_phys_bytes: mem.ullAvailPhys,
        total_pagefile_bytes: mem.ullTotalPageFile,
        avail_pagefile_bytes: mem.ullAvailPageFile,
    })
}

/// Queries cumulative system CPU times via `GetSystemTimes`.
pub fn query_system_times() -> SysResult<SystemTimesRaw> {
    let mut idle: FILETIME = unsafe { zeroed() };
    let mut kernel: FILETIME = unsafe { zeroed() };
    let mut user: FILETIME = unsafe { zeroed() };

    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetSystemTimes",
            code: unsafe { GetLastError() },
        });
    }

    Ok(SystemTimesRaw {
        idle_100ns: filetime_to_u64(idle),
        kernel_100ns: filetime_to_u64(kernel),
        user_100ns: filetime_to_u64(user),
    })
}

/// Queries current process RSS, Peak RSS, Private Bytes, Open Handle Count, and CPU time.
pub fn query_self_metrics() -> SysResult<SelfProcessMetrics> {
    let current = unsafe { GetCurrentProcess() };

    let mut pmc: PROCESS_MEMORY_COUNTERS_EX = unsafe { zeroed() };
    pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;

    let ok = unsafe {
        GetProcessMemoryInfo(
            current,
            (&mut pmc as *mut PROCESS_MEMORY_COUNTERS_EX) as *mut PROCESS_MEMORY_COUNTERS,
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
    };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetProcessMemoryInfo",
            code: unsafe { GetLastError() },
        });
    }

    let mut handle_count: u32 = 0;
    let ok = unsafe { GetProcessHandleCount(current, &mut handle_count) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetProcessHandleCount",
            code: unsafe { GetLastError() },
        });
    }

    let mut creation: FILETIME = unsafe { zeroed() };
    let mut exit: FILETIME = unsafe { zeroed() };
    let mut kernel: FILETIME = unsafe { zeroed() };
    let mut user: FILETIME = unsafe { zeroed() };
    let ok = unsafe { GetProcessTimes(current, &mut creation, &mut exit, &mut kernel, &mut user) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetProcessTimes",
            code: unsafe { GetLastError() },
        });
    }

    Ok(SelfProcessMetrics {
        working_set_bytes: pmc.WorkingSetSize as u64,
        peak_working_set_bytes: pmc.PeakWorkingSetSize as u64,
        private_bytes: pmc.PrivateUsage as u64,
        handle_count,
        cpu_time_100ns: filetime_to_u64(kernel).saturating_add(filetime_to_u64(user)),
    })
}
