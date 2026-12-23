//! Faithful Win32/NT Multi-Resource QoS primitives:
//! - Exact query + restore of `ProcessPowerThrottling` (EcoQoS / HighQoS / Default)
//! - Exact query + set/restore of `ProcessMemoryPriority` (Standby Cache protection)
//! - Exact query + set/restore of `ProcessIoPriority` via `ntdll.dll` (`NtQuery/SetInformationProcess`)

use core::ffi::c_void;
use core::mem::size_of;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{GetLastError, HANDLE, NTSTATUS};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Threading::{
    GetProcessInformation, ProcessMemoryPriority, ProcessPowerThrottling, SetProcessInformation,
    MEMORY_PRIORITY_BELOW_NORMAL, MEMORY_PRIORITY_INFORMATION, MEMORY_PRIORITY_LOW,
    MEMORY_PRIORITY_MEDIUM, MEMORY_PRIORITY_NORMAL, MEMORY_PRIORITY_VERY_LOW,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
};

use crate::{SysError, SysResult};

/// Exact pre-intervention `PROCESS_POWER_THROTTLING_STATE` masks captured via `GetProcessInformation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PowerThrottlingRaw {
    pub control_mask: u32,
    pub state_mask: u32,
}

/// Windows 10/11 Process Memory Priority levels (`ProcessMemoryPriority`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum MemoryPriorityLevel {
    VeryLow = 1,
    Low = 2,
    Medium = 3,
    BelowNormal = 4,
    Normal = 5,
}

impl MemoryPriorityLevel {
    pub const fn to_win32(self) -> u32 {
        match self {
            Self::VeryLow => MEMORY_PRIORITY_VERY_LOW,
            Self::Low => MEMORY_PRIORITY_LOW,
            Self::Medium => MEMORY_PRIORITY_MEDIUM,
            Self::BelowNormal => MEMORY_PRIORITY_BELOW_NORMAL,
            Self::Normal => MEMORY_PRIORITY_NORMAL,
        }
    }

    pub const fn from_win32(raw: u32) -> Option<Self> {
        match raw {
            MEMORY_PRIORITY_VERY_LOW => Some(Self::VeryLow),
            MEMORY_PRIORITY_LOW => Some(Self::Low),
            MEMORY_PRIORITY_MEDIUM => Some(Self::Medium),
            MEMORY_PRIORITY_BELOW_NORMAL => Some(Self::BelowNormal),
            MEMORY_PRIORITY_NORMAL => Some(Self::Normal),
            _ => None,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        Self::from_win32(v as u32)
    }
}

/// Windows NT `IO_PRIORITY_HINT` levels for `ProcessIoPriority` (`0x21`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum IoPriorityHint {
    VeryLow = 0,
    Low = 1,
    Normal = 2,
    High = 3,
}

impl IoPriorityHint {
    pub const fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::VeryLow),
            1 => Some(Self::Low),
            2 => Some(Self::Normal),
            3 => Some(Self::High),
            _ => None,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        Self::from_u32(v as u32)
    }
}

const PROCESS_IO_PRIORITY_CLASS: u32 = 0x21;
const SUPPORTED_POWER_MASK: u32 =
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;

type NtQueryInfoProcFn =
    unsafe extern "system" fn(HANDLE, u32, *mut c_void, u32, *mut u32) -> NTSTATUS;
type NtSetInfoProcFn = unsafe extern "system" fn(HANDLE, u32, *const c_void, u32) -> NTSTATUS;

struct NtProcessIoFns {
    query: Option<NtQueryInfoProcFn>,
    set: Option<NtSetInfoProcFn>,
}

fn nt_process_io_fns() -> &'static NtProcessIoFns {
    static FNS: OnceLock<NtProcessIoFns> = OnceLock::new();
    FNS.get_or_init(|| unsafe {
        let h = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        if h.is_null() {
            return NtProcessIoFns {
                query: None,
                set: None,
            };
        }
        let q = GetProcAddress(h, c"NtQueryInformationProcess".as_ptr().cast())
            .map(|p| core::mem::transmute::<_, NtQueryInfoProcFn>(p));
        let s = GetProcAddress(h, c"NtSetInformationProcess".as_ptr().cast())
            .map(|p| core::mem::transmute::<_, NtSetInfoProcFn>(p));
        NtProcessIoFns { query: q, set: s }
    })
}

/// Queries the exact current `PROCESS_POWER_THROTTLING_STATE` (EcoQoS / HighQoS / OS default).
pub(crate) fn read_power_throttling_raw(handle: *mut c_void) -> SysResult<PowerThrottlingRaw> {
    let mut info = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: 0,
        StateMask: 0,
    };
    let ok = unsafe {
        GetProcessInformation(
            handle,
            ProcessPowerThrottling,
            (&mut info as *mut PROCESS_POWER_THROTTLING_STATE) as *mut c_void,
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetProcessInformation(ProcessPowerThrottling)",
            code: unsafe { GetLastError() },
        });
    }
    let cm = info.ControlMask & SUPPORTED_POWER_MASK;
    Ok(PowerThrottlingRaw {
        control_mask: cm,
        state_mask: info.StateMask & cm,
    })
}

/// Restores exact `PROCESS_POWER_THROTTLING_STATE` masks previously captured via `GetProcessInformation`.
pub(crate) fn write_power_throttling_raw(
    handle: *mut c_void,
    raw: PowerThrottlingRaw,
) -> SysResult<()> {
    let cm = raw.control_mask & SUPPORTED_POWER_MASK;
    let info = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: cm,
        StateMask: raw.state_mask & cm,
    };
    let ok = unsafe {
        SetProcessInformation(
            handle,
            ProcessPowerThrottling,
            (&info as *const PROCESS_POWER_THROTTLING_STATE) as *const c_void,
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "SetProcessInformation(ProcessPowerThrottling:restore)",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

/// Queries the exact current `ProcessMemoryPriority` (`1..=5`).
pub(crate) fn read_memory_priority_raw(handle: *mut c_void) -> SysResult<MemoryPriorityLevel> {
    let mut info = MEMORY_PRIORITY_INFORMATION { MemoryPriority: 0 };
    let ok = unsafe {
        GetProcessInformation(
            handle,
            ProcessMemoryPriority,
            (&mut info as *mut MEMORY_PRIORITY_INFORMATION) as *mut c_void,
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetProcessInformation(ProcessMemoryPriority)",
            code: unsafe { GetLastError() },
        });
    }
    MemoryPriorityLevel::from_win32(info.MemoryPriority).ok_or(SysError::Win32 {
        api: "GetProcessInformation(UnknownMemoryPriority)",
        code: info.MemoryPriority,
    })
}

/// Applies `ProcessMemoryPriority` (controls Windows Standby Cache eviction urgency).
pub(crate) fn set_memory_priority_raw(
    handle: *mut c_void,
    level: MemoryPriorityLevel,
) -> SysResult<()> {
    let info = MEMORY_PRIORITY_INFORMATION {
        MemoryPriority: level.to_win32(),
    };
    let ok = unsafe {
        SetProcessInformation(
            handle,
            ProcessMemoryPriority,
            (&info as *const MEMORY_PRIORITY_INFORMATION) as *const c_void,
            size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "SetProcessInformation(ProcessMemoryPriority)",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

/// Queries exact current `ProcessIoPriority` via `NtQueryInformationProcess(0x21)`.
pub(crate) fn read_io_priority_raw(handle: *mut c_void) -> SysResult<IoPriorityHint> {
    let Some(query_fn) = nt_process_io_fns().query else {
        return Err(SysError::InvalidHandle {
            api: "NtQueryInformationProcess",
        });
    };
    let mut val: u32 = 2;
    let mut ret_len: u32 = 0;
    let status = unsafe {
        query_fn(
            handle,
            PROCESS_IO_PRIORITY_CLASS,
            (&mut val as *mut u32) as *mut c_void,
            size_of::<u32>() as u32,
            &mut ret_len,
        )
    };
    if status < 0 {
        return Err(SysError::NtStatus {
            api: "NtQueryInformationProcess(ProcessIoPriority)",
            status,
        });
    }
    IoPriorityHint::from_u32(val).ok_or(SysError::NtStatus {
        api: "NtQueryInformationProcess(UnknownIoPriority)",
        status: val as i32,
    })
}

/// Applies `ProcessIoPriority` via `NtSetInformationProcess(0x21)`.
pub(crate) fn set_io_priority_raw(handle: *mut c_void, hint: IoPriorityHint) -> SysResult<()> {
    let Some(set_fn) = nt_process_io_fns().set else {
        return Err(SysError::InvalidHandle {
            api: "NtSetInformationProcess",
        });
    };
    let val: u32 = hint as u32;
    let status = unsafe {
        set_fn(
            handle,
            PROCESS_IO_PRIORITY_CLASS,
            (&val as *const u32) as *const c_void,
            size_of::<u32>() as u32,
        )
    };
    if status < 0 {
        return Err(SysError::NtStatus {
            api: "NtSetInformationProcess(ProcessIoPriority)",
            status,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    #[test]
    fn faithful_power_throttling_memory_and_io_priority_round_trip() {
        let _lock = crate::SELF_QOS_TEST_LOCK
            .lock()
            .expect("self qos test lock");
        let h = unsafe { GetCurrentProcess() };
        let orig_pt = read_power_throttling_raw(h).expect("query ProcessPowerThrottling");
        let orig_mem = read_memory_priority_raw(h).expect("query ProcessMemoryPriority");
        let orig_io = read_io_priority_raw(h).expect("query ProcessIoPriority");

        // Mutate EcoQoS -> Low MemoryPriority -> Low IoPriority, verify reads, then faithfully restore!
        write_power_throttling_raw(
            h,
            PowerThrottlingRaw {
                control_mask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                state_mask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            },
        )
        .expect("enable EcoQoS");
        let mid_pt = read_power_throttling_raw(h).expect("read mutated EcoQoS");
        assert_eq!(
            mid_pt.state_mask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        );

        set_memory_priority_raw(h, MemoryPriorityLevel::Low).expect("set Low MemoryPriority");
        assert_eq!(
            read_memory_priority_raw(h).unwrap(),
            MemoryPriorityLevel::Low
        );

        set_io_priority_raw(h, IoPriorityHint::Low).expect("set Low IoPriority");
        assert_eq!(read_io_priority_raw(h).unwrap(), IoPriorityHint::Low);

        // Faithful exact restoration back to original state
        set_io_priority_raw(h, orig_io).expect("restore IoPriority");
        set_memory_priority_raw(h, orig_mem).expect("restore MemoryPriority");
        write_power_throttling_raw(h, orig_pt).expect("restore PowerThrottling");

        assert_eq!(read_power_throttling_raw(h).unwrap(), orig_pt);
        assert_eq!(read_memory_priority_raw(h).unwrap(), orig_mem);
        assert_eq!(read_io_priority_raw(h).unwrap(), orig_io);
    }
}
