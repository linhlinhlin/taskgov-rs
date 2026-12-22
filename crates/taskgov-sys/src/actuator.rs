//! Win32 Resource Governor actuator primitives (`SetPriorityClass`, `SetProcessDefaultCpuSets`,
//! `SetProcessAffinityMask`, EcoQoS `ProcessPowerThrottling`, `K32EmptyWorkingSet`, Power Plans).
//!
//! Every process handle and Win32 heap allocation (`LocalAlloc` from `PowerGetActiveScheme`)
//! is wrapped in RAII guards so 24/7 enforcement never leaks kernel handles or memory.

use core::ffi::c_void;
use core::fmt;
use core::mem::size_of;
use core::ptr;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{GetLastError, LocalFree, ERROR_SUCCESS, HLOCAL};
use windows_sys::Win32::System::Power::{PowerGetActiveScheme, PowerSetActiveScheme};
use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetPriorityClass, GetProcessDefaultCpuSets, ProcessPowerThrottling,
    SetPriorityClass, SetProcessAffinityMask, SetProcessDefaultCpuSets, SetProcessInformation,
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS,
    IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA,
};

use crate::handle::OwnedHandle;
use crate::{SysError, SysResult};

/// Safe subset of Windows process priority classes (intentionally omits `REALTIME_PRIORITY_CLASS`
/// to avoid starving kernel/input threads).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PriorityClass {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
}

impl PriorityClass {
    pub const fn to_win32(self) -> u32 {
        match self {
            Self::Idle => IDLE_PRIORITY_CLASS,
            Self::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            Self::Normal => NORMAL_PRIORITY_CLASS,
            Self::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
            Self::High => HIGH_PRIORITY_CLASS,
        }
    }

    pub const fn from_win32(raw: u32) -> Option<Self> {
        match raw {
            IDLE_PRIORITY_CLASS => Some(Self::Idle),
            BELOW_NORMAL_PRIORITY_CLASS => Some(Self::BelowNormal),
            NORMAL_PRIORITY_CLASS => Some(Self::Normal),
            ABOVE_NORMAL_PRIORITY_CLASS => Some(Self::AboveNormal),
            HIGH_PRIORITY_CLASS => Some(Self::High),
            _ => None,
        }
    }
}

/// Windows 10/11 Process Power Throttling (EcoQoS / Efficiency Mode) state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EcoQosState {
    /// Forces Efficiency Mode (routes toward E-cores and lowers frequency/power).
    Enabled,
    /// Forces HighQoS (prevents Windows from throttling a latency-sensitive process).
    Disabled,
    /// Clears override and returns control to the Windows OS scheduler.
    Default,
}

/// Windows Power Plan scheme GUID with standard built-in plan constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PowerSchemeGuid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl PowerSchemeGuid {
    pub const BALANCED: Self = Self {
        data1: 0x381b_4222,
        data2: 0xf694,
        data3: 0x41f0,
        data4: [0x96, 0x85, 0xff, 0x5b, 0xb2, 0x60, 0xdf, 0x2e],
    };

    pub const HIGH_PERFORMANCE: Self = Self {
        data1: 0x8c5e_7fda,
        data2: 0xe8bf,
        data3: 0x4a96,
        data4: [0x9a, 0x85, 0xa6, 0xe2, 0x3a, 0x8c, 0x63, 0x5c],
    };

    pub const POWER_SAVER: Self = Self {
        data1: 0xa184_1308,
        data2: 0x3541,
        data3: 0x4fab,
        data4: [0xbc, 0x81, 0xf7, 0x15, 0x56, 0xf2, 0x0b, 0x4a],
    };

    pub const ULTIMATE_PERFORMANCE: Self = Self {
        data1: 0xe9a4_2b02,
        data2: 0xd5df,
        data3: 0x448d,
        data4: [0xaa, 0x00, 0x03, 0xf1, 0x47, 0x49, 0xeb, 0x61],
    };

    pub const fn from_win32(g: GUID) -> Self {
        Self {
            data1: g.data1,
            data2: g.data2,
            data3: g.data3,
            data4: g.data4,
        }
    }

    pub const fn to_win32(self) -> GUID {
        GUID {
            data1: self.data1,
            data2: self.data2,
            data3: self.data3,
            data4: self.data4,
        }
    }

    /// Parses a standard hyphenated GUID (`xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`).
    pub fn parse(s: &str) -> Option<Self> {
        let trimmed = s.trim().trim_matches(|c| c == '{' || c == '}');
        let parts: Vec<&str> = trimmed.split('-').collect();
        if parts.len() != 5 {
            return None;
        }
        let data1 = u32::from_str_radix(parts[0], 16).ok()?;
        let data2 = u16::from_str_radix(parts[1], 16).ok()?;
        let data3 = u16::from_str_radix(parts[2], 16).ok()?;
        if parts[3].len() != 4 || parts[4].len() != 12 {
            return None;
        }
        let mut data4 = [0u8; 8];
        data4[0] = u8::from_str_radix(&parts[3][0..2], 16).ok()?;
        data4[1] = u8::from_str_radix(&parts[3][2..4], 16).ok()?;
        for i in 0..6 {
            data4[2 + i] = u8::from_str_radix(&parts[4][i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Self {
            data1,
            data2,
            data3,
            data4,
        })
    }

    /// Returns a human-friendly name for standard Windows Power Plans, if recognized.
    pub fn friendly_name(&self) -> &'static str {
        if *self == Self::BALANCED {
            "Balanced"
        } else if *self == Self::HIGH_PERFORMANCE {
            "High Performance"
        } else if *self == Self::POWER_SAVER {
            "Power Saver"
        } else if *self == Self::ULTIMATE_PERFORMANCE {
            "Ultimate Performance"
        } else {
            "Custom"
        }
    }
}

impl fmt::Display for PowerSchemeGuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            self.data1,
            self.data2,
            self.data3,
            self.data4[0],
            self.data4[1],
            self.data4[2],
            self.data4[3],
            self.data4[4],
            self.data4[5],
            self.data4[6],
            self.data4[7],
        )
    }
}

/// RAII guard for memory allocated by Win32 `LocalAlloc` (e.g., `PowerGetActiveScheme`).
struct LocalAllocGuard {
    ptr: HLOCAL,
}

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                let _ = LocalFree(self.ptr);
            }
            self.ptr = ptr::null_mut();
        }
    }
}

/// Helper to execute an operation against either `GetCurrentProcess()` (no handle opened)
/// or an RAII-managed `OwnedHandle` for another PID.
fn with_process_handle<T>(
    pid: u32,
    access: u32,
    f: impl FnOnce(*mut c_void) -> SysResult<T>,
) -> SysResult<T> {
    if pid == std::process::id() {
        let raw = unsafe { GetCurrentProcess() };
        f(raw)
    } else {
        let owned = OwnedHandle::open_process(pid, access)?;
        f(owned.as_raw())
    }
}

/// Reads the current Win32 priority class for `pid`.
pub fn get_process_priority(pid: u32) -> SysResult<PriorityClass> {
    with_process_handle(pid, PROCESS_QUERY_LIMITED_INFORMATION, |h| {
        let raw = unsafe { GetPriorityClass(h) };
        if raw == 0 {
            return Err(SysError::Win32 {
                api: "GetPriorityClass",
                code: unsafe { GetLastError() },
            });
        }
        Ok(PriorityClass::from_win32(raw).unwrap_or(PriorityClass::Normal))
    })
}

/// Sets the Win32 priority class for `pid` via `SetPriorityClass`.
pub fn set_process_priority(pid: u32, priority: PriorityClass) -> SysResult<()> {
    with_process_handle(pid, PROCESS_SET_INFORMATION, |h| {
        let ok = unsafe { SetPriorityClass(h, priority.to_win32()) };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "SetPriorityClass",
                code: unsafe { GetLastError() },
            });
        }
        Ok(())
    })
}

/// Assigns soft core placement (`SetProcessDefaultCpuSets`) for `pid`.
///
/// Passing an empty slice (`&[]`) clears the process's default CPU Sets and restores
/// full system scheduling across all P-cores and E-cores.
pub fn set_process_default_cpu_sets(pid: u32, cpu_set_ids: &[u32]) -> SysResult<()> {
    with_process_handle(pid, PROCESS_SET_LIMITED_INFO_OR_FULL, |h| {
        let (ptr, count) = if cpu_set_ids.is_empty() {
            (ptr::null(), 0u32)
        } else {
            (cpu_set_ids.as_ptr(), cpu_set_ids.len() as u32)
        };
        let ok = unsafe { SetProcessDefaultCpuSets(h, ptr, count) };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "SetProcessDefaultCpuSets",
                code: unsafe { GetLastError() },
            });
        }
        Ok(())
    })
}

// `SetProcessDefaultCpuSets` requires `PROCESS_SET_LIMITED_INFORMATION` (0x2000),
// which is also granted by `PROCESS_SET_INFORMATION` (0x0200).
const PROCESS_SET_LIMITED_INFO_OR_FULL: u32 = PROCESS_SET_INFORMATION;

/// Queries the currently configured default CPU Set IDs for `pid` (empty means OS default).
pub fn get_process_default_cpu_sets(pid: u32) -> SysResult<Vec<u32>> {
    with_process_handle(pid, PROCESS_QUERY_LIMITED_INFORMATION, |h| {
        let mut required: u32 = 0;
        let _ = unsafe { GetProcessDefaultCpuSets(h, ptr::null_mut(), 0, &mut required) };
        if required == 0 {
            return Ok(Vec::new());
        }
        let mut ids = vec![0u32; required as usize];
        let mut actual: u32 = 0;
        let ok = unsafe {
            GetProcessDefaultCpuSets(h, ids.as_mut_ptr(), ids.len() as u32, &mut actual)
        };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "GetProcessDefaultCpuSets",
                code: unsafe { GetLastError() },
            });
        }
        ids.truncate(actual as usize);
        Ok(ids)
    })
}

/// Applies an explicit hard CPU affinity bitmask (`SetProcessAffinityMask`) for `pid`.
///
/// Prefer [`set_process_default_cpu_sets`] on hybrid P/E-core CPUs unless hard pinning
/// is explicitly requested by a user rule.
pub fn set_process_affinity_mask(pid: u32, mask: usize) -> SysResult<()> {
    if mask == 0 {
        return Err(SysError::Win32 {
            api: "SetProcessAffinityMask(zero_mask)",
            code: 87, // ERROR_INVALID_PARAMETER
        });
    }
    with_process_handle(pid, PROCESS_SET_INFORMATION, |h| {
        let ok = unsafe { SetProcessAffinityMask(h, mask) };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "SetProcessAffinityMask",
                code: unsafe { GetLastError() },
            });
        }
        Ok(())
    })
}

/// Configures Windows Efficiency Mode (EcoQoS) for `pid` via
/// `SetProcessInformation(ProcessPowerThrottling)`.
pub fn set_process_eco_qos(pid: u32, state: EcoQosState) -> SysResult<()> {
    let (control_mask, state_mask) = match state {
        EcoQosState::Enabled => (
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        ),
        EcoQosState::Disabled => (PROCESS_POWER_THROTTLING_EXECUTION_SPEED, 0),
        EcoQosState::Default => (0, 0),
    };

    let info = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: control_mask,
        StateMask: state_mask,
    };

    with_process_handle(pid, PROCESS_SET_INFORMATION, |h| {
        let ok = unsafe {
            SetProcessInformation(
                h,
                ProcessPowerThrottling,
                (&info as *const PROCESS_POWER_THROTTLING_STATE) as *const c_void,
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            )
        };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "SetProcessInformation(ProcessPowerThrottling)",
                code: unsafe { GetLastError() },
            });
        }
        Ok(())
    })
}

/// Trims a process's working set via `K32EmptyWorkingSet` (`kernel32.dll`).
///
/// Callers should gate this behind system RAM pressure, idle-CPU checks, and per-process
/// cooldown (SmartTrim policy) to avoid inducing page-fault thrashing.
pub fn trim_process_working_set(pid: u32) -> SysResult<()> {
    with_process_handle(
        pid,
        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA,
        |h| {
            let ok = unsafe { K32EmptyWorkingSet(h) };
            if ok == 0 {
                return Err(SysError::Win32 {
                    api: "K32EmptyWorkingSet",
                    code: unsafe { GetLastError() },
                });
            }
            Ok(())
        },
    )
}

/// Queries the currently active Windows Power Plan GUID via `PowerGetActiveScheme`.
pub fn get_active_power_scheme() -> SysResult<PowerSchemeGuid> {
    let mut guid_ptr: *mut GUID = ptr::null_mut();
    let status = unsafe { PowerGetActiveScheme(ptr::null_mut(), &mut guid_ptr) };
    if status != ERROR_SUCCESS || guid_ptr.is_null() {
        return Err(SysError::Win32 {
            api: "PowerGetActiveScheme",
            code: status,
        });
    }
    let _guard = LocalAllocGuard {
        ptr: guid_ptr as HLOCAL,
    };
    let guid = unsafe { *guid_ptr };
    Ok(PowerSchemeGuid::from_win32(guid))
}

/// Switches the active Windows Power Plan via `PowerSetActiveScheme`.
pub fn set_active_power_scheme(scheme: &PowerSchemeGuid) -> SysResult<()> {
    let raw = scheme.to_win32();
    let status = unsafe { PowerSetActiveScheme(ptr::null_mut(), &raw) };
    if status != ERROR_SUCCESS {
        return Err(SysError::Win32 {
            api: "PowerSetActiveScheme",
            code: status,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::PowerSchemeGuid;

    #[test]
    fn power_scheme_guid_round_trips() {
        let s = PowerSchemeGuid::BALANCED.to_string();
        assert_eq!(s, "381b4222-f694-41f0-9685-ff5bb260df2e");
        let parsed = PowerSchemeGuid::parse(&s).expect("parse balanced GUID");
        assert_eq!(parsed, PowerSchemeGuid::BALANCED);
        assert_eq!(parsed.friendly_name(), "Balanced");
    }
}
