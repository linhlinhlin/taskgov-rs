//! Win32 Resource Governor actuator primitives (`SetPriorityClass`, `SetProcessDefaultCpuSets`,
//! `SetProcessAffinityMask`, EcoQoS `ProcessPowerThrottling`, `K32EmptyWorkingSet`, Power Plans).
//!
//! Every process handle and Win32 heap allocation (`LocalAlloc` from `PowerGetActiveScheme`)
//! is wrapped in RAII guards so 24/7 enforcement never leaks kernel handles or memory.

use core::ffi::c_void;
use core::mem::size_of;
use core::ptr;

use windows_sys::Win32::Foundation::{GetLastError, FILETIME};
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, K32EmptyWorkingSet, PROCESS_MEMORY_COUNTERS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetPriorityClass, GetProcessAffinityMask,
    GetProcessDefaultCpuSets, GetProcessTimes, ProcessPowerThrottling, SetPriorityClass,
    SetProcessAffinityMask, SetProcessDefaultCpuSets, SetProcessInformation, SetThreadPriority,
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, HIGH_PRIORITY_CLASS,
    IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA,
    REALTIME_PRIORITY_CLASS, THREAD_PRIORITY_ABOVE_NORMAL,
};

use crate::handle::OwnedHandle;
use crate::process_qos::{
    read_io_priority_raw, read_memory_priority_raw, read_power_throttling_raw, set_io_priority_raw,
    set_memory_priority_raw, write_power_throttling_raw, IoPriorityHint, MemoryPriorityLevel,
    PowerThrottlingRaw,
};
use crate::{ResourceRestoreMask, SysError, SysResult};

/// Complete Windows process priority classes (including `Realtime` so `GetPriorityClass`
/// never silently maps a realtime process to `Normal`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PriorityClass {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
    Realtime,
}

impl PriorityClass {
    pub const fn to_win32(self) -> u32 {
        match self {
            Self::Idle => IDLE_PRIORITY_CLASS,
            Self::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            Self::Normal => NORMAL_PRIORITY_CLASS,
            Self::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
            Self::High => HIGH_PRIORITY_CLASS,
            Self::Realtime => REALTIME_PRIORITY_CLASS,
        }
    }

    pub const fn from_win32(raw: u32) -> Option<Self> {
        match raw {
            IDLE_PRIORITY_CLASS => Some(Self::Idle),
            BELOW_NORMAL_PRIORITY_CLASS => Some(Self::BelowNormal),
            NORMAL_PRIORITY_CLASS => Some(Self::Normal),
            ABOVE_NORMAL_PRIORITY_CLASS => Some(Self::AboveNormal),
            HIGH_PRIORITY_CLASS => Some(Self::High),
            REALTIME_PRIORITY_CLASS => Some(Self::Realtime),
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
    with_process_handle(pid, PROCESS_QUERY_LIMITED_INFORMATION, read_cpu_sets_raw)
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

/// Elevates only the calling control-plane thread to `THREAD_PRIORITY_ABOVE_NORMAL` so
/// the Resource Governor loop cannot be starved by a 100%-CPU `Normal`-priority hog.
pub fn set_current_thread_above_normal() -> SysResult<()> {
    let ok = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "SetThreadPriority(ABOVE_NORMAL)",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

/// Faithful snapshot of a process's pre-intervention Win32/NT scheduling & QoS attributes
/// captured right before mutation so restoration returns the exact prior priority, default
/// CPU sets, hard affinity mask, `ProcessPowerThrottling` (EcoQoS), `ProcessMemoryPriority`,
/// and `ProcessIoPriority`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedProcessState {
    pub priority: PriorityClass,
    pub default_cpu_sets: Vec<u32>,
    pub affinity_mask: Option<usize>,
    pub power_throttling: Option<PowerThrottlingRaw>,
    pub memory_priority: Option<MemoryPriorityLevel>,
    pub io_priority: Option<IoPriorityHint>,
}

/// Set of multi-resource process-level Win32/NT controls applied transactionally on one handle.
#[derive(Debug, Clone, Default)]
pub struct ProcessControlPatch<'a> {
    pub priority: Option<PriorityClass>,
    pub cpu_sets: Option<&'a [u32]>,
    pub affinity_mask: Option<usize>,
    pub eco_qos: Option<EcoQosState>,
    pub memory_priority: Option<MemoryPriorityLevel>,
    pub io_priority: Option<IoPriorityHint>,
}

/// Zero-TOCTOU identity-verified process handle.
///
/// Opens a kernel handle once, queries `GetProcessTimes`, and proves the handle's
/// `creation_time_100ns` matches the expected `(pid, creation_time_100ns)` tuple before
/// permitting any Win32 scheduling or memory mutation — closing the PID-reuse race.
pub struct VerifiedProcessHandle {
    pid: u32,
    owned: Option<OwnedHandle>,
    raw: *mut c_void,
}

#[inline]
fn filetime_to_i64(ft: FILETIME) -> i64 {
    (((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)) as i64
}

fn read_creation_time_raw(handle: *mut c_void) -> SysResult<i64> {
    let mut create: FILETIME = unsafe { core::mem::zeroed() };
    let mut exit: FILETIME = unsafe { core::mem::zeroed() };
    let mut kernel: FILETIME = unsafe { core::mem::zeroed() };
    let mut user: FILETIME = unsafe { core::mem::zeroed() };
    let ok = unsafe { GetProcessTimes(handle, &mut create, &mut exit, &mut kernel, &mut user) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetProcessTimes",
            code: unsafe { GetLastError() },
        });
    }
    Ok(filetime_to_i64(create))
}

fn read_priority_raw(handle: *mut c_void) -> SysResult<PriorityClass> {
    let raw = unsafe { GetPriorityClass(handle) };
    if raw == 0 {
        return Err(SysError::Win32 {
            api: "GetPriorityClass",
            code: unsafe { GetLastError() },
        });
    }
    Ok(PriorityClass::from_win32(raw).unwrap_or(PriorityClass::Normal))
}

fn set_priority_raw(handle: *mut c_void, priority: PriorityClass) -> SysResult<()> {
    let ok = unsafe { SetPriorityClass(handle, priority.to_win32()) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "SetPriorityClass",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

fn read_cpu_sets_raw(handle: *mut c_void) -> SysResult<Vec<u32>> {
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    let mut required: u32 = 0;
    let first_ok = unsafe { GetProcessDefaultCpuSets(handle, ptr::null_mut(), 0, &mut required) };
    if first_ok != 0 {
        if required == 0 {
            return Ok(Vec::new());
        }
    } else {
        let err = unsafe { GetLastError() };
        if err != ERROR_INSUFFICIENT_BUFFER || required == 0 {
            return Err(SysError::Win32 {
                api: "GetProcessDefaultCpuSets",
                code: err,
            });
        }
    }
    let mut ids = vec![0u32; required as usize];
    let mut actual: u32 = 0;
    let ok = unsafe {
        GetProcessDefaultCpuSets(handle, ids.as_mut_ptr(), ids.len() as u32, &mut actual)
    };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetProcessDefaultCpuSets",
            code: unsafe { GetLastError() },
        });
    }
    ids.truncate(actual as usize);
    Ok(ids)
}

fn set_cpu_sets_raw(handle: *mut c_void, cpu_set_ids: &[u32]) -> SysResult<()> {
    let (ptr_ids, count) = if cpu_set_ids.is_empty() {
        (ptr::null(), 0u32)
    } else {
        (cpu_set_ids.as_ptr(), cpu_set_ids.len() as u32)
    };
    let ok = unsafe { SetProcessDefaultCpuSets(handle, ptr_ids, count) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "SetProcessDefaultCpuSets",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

fn read_affinity_raw(handle: *mut c_void) -> SysResult<usize> {
    let mut proc_mask: usize = 0;
    let mut sys_mask: usize = 0;
    let ok = unsafe { GetProcessAffinityMask(handle, &mut proc_mask, &mut sys_mask) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetProcessAffinityMask",
            code: unsafe { GetLastError() },
        });
    }
    Ok(proc_mask)
}

fn set_affinity_raw(handle: *mut c_void, mask: usize) -> SysResult<()> {
    if mask == 0 {
        return Err(SysError::Win32 {
            api: "SetProcessAffinityMask(zero_mask)",
            code: 87,
        });
    }
    let ok = unsafe { SetProcessAffinityMask(handle, mask) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "SetProcessAffinityMask",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

fn set_eco_qos_raw(handle: *mut c_void, state: EcoQosState) -> SysResult<()> {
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
            api: "SetProcessInformation(ProcessPowerThrottling)",
            code: unsafe { GetLastError() },
        });
    }
    Ok(())
}

impl VerifiedProcessHandle {
    /// Opens `pid` with `access | PROCESS_QUERY_LIMITED_INFORMATION` and verifies that
    /// its kernel `creation_time_100ns` matches `expected_creation_time_100ns` (when > 0).
    pub fn open_verified(
        pid: u32,
        expected_creation_time_100ns: i64,
        access: u32,
    ) -> SysResult<Self> {
        let full_access = access | PROCESS_QUERY_LIMITED_INFORMATION;
        let (owned, raw) = if pid == std::process::id() {
            (None, unsafe { GetCurrentProcess() })
        } else {
            let h = OwnedHandle::open_process(pid, full_access)?;
            let ptr_h = h.as_raw();
            (Some(h), ptr_h)
        };

        if expected_creation_time_100ns > 0 {
            let actual = read_creation_time_raw(raw)?;
            if actual != expected_creation_time_100ns {
                drop(owned);
                return Err(SysError::IdentityMismatch {
                    pid,
                    expected_creation_time: expected_creation_time_100ns,
                    actual_creation_time: actual,
                });
            }
        }

        Ok(Self { pid, owned, raw })
    }

    #[inline]
    pub fn pid(&self) -> u32 {
        self.pid
    }

    #[inline]
    pub(crate) fn raw_handle(&self) -> windows_sys::Win32::Foundation::HANDLE {
        self.raw
    }

    /// Checks directly on this verified kernel handle whether the process runs at Realtime priority.
    pub(crate) fn is_realtime(&self) -> SysResult<bool> {
        Ok(read_priority_raw(self.raw)? == PriorityClass::Realtime)
    }

    /// Snapshots the process's complete pre-intervention Win32/NT attributes: priority class,
    /// default CPU Set IDs, optional hard affinity mask, exact `ProcessPowerThrottling`,
    /// `ProcessMemoryPriority`, and `ProcessIoPriority`. Propagates query errors for every
    /// attribute that will be mutated so canonical snapshots stay complete (`B1`).
    pub fn snapshot_state(
        &self,
        capture_affinity: bool,
        require_power_throttling: bool,
        require_memory_priority: bool,
        require_io_priority: bool,
    ) -> SysResult<SavedProcessState> {
        let priority = read_priority_raw(self.raw)?;
        let default_cpu_sets = read_cpu_sets_raw(self.raw)?;
        let affinity_mask = if capture_affinity {
            Some(read_affinity_raw(self.raw)?)
        } else {
            None
        };
        // Capture each optional QoS attribute ONLY when this patch mutates it, preventing
        // an earlier unrelated mutation (e.g. priority-only) from freezing a stale opportunistic
        // snapshot before a later rule mutates that QoS resource (`B5`).
        let power_throttling = if require_power_throttling {
            Some(read_power_throttling_raw(self.raw)?)
        } else {
            None
        };
        let memory_priority = if require_memory_priority {
            Some(read_memory_priority_raw(self.raw)?)
        } else {
            None
        };
        let io_priority = if require_io_priority {
            Some(read_io_priority_raw(self.raw)?)
        } else {
            None
        };
        Ok(SavedProcessState {
            priority,
            default_cpu_sets,
            affinity_mask,
            power_throttling,
            memory_priority,
            io_priority,
        })
    }

    /// Applies `patch` transactionally on this verified handle: if any later mutation step
    /// fails, every earlier step in this patch is rolled back to `saved`. If rollback itself
    /// fails, returns [`SysError::PartialRollbackFailed`] carrying the exact `saved` snapshot
    /// so callers can enqueue `PendingRestore` instead of orphaning OS state (`B1`).
    pub fn apply_transactional(
        &self,
        patch: &ProcessControlPatch<'_>,
    ) -> SysResult<SavedProcessState> {
        let saved = self.snapshot_state(
            patch.affinity_mask.is_some(),
            patch.eco_qos.is_some(),
            patch.memory_priority.is_some(),
            patch.io_priority.is_some(),
        )?;
        let mut applied_prio = false;
        let mut applied_cpu_sets = false;
        let mut applied_affinity = false;
        let mut applied_eco = false;
        let mut applied_mem_prio = false;
        let mut applied_io_prio = false;

        let res: SysResult<()> = (|| {
            if let Some(p) = patch.priority {
                set_priority_raw(self.raw, p)?;
                applied_prio = true;
            }
            if let Some(ids) = patch.cpu_sets {
                set_cpu_sets_raw(self.raw, ids)?;
                applied_cpu_sets = true;
            }
            if let Some(mask) = patch.affinity_mask {
                set_affinity_raw(self.raw, mask)?;
                applied_affinity = true;
            }
            if let Some(eco) = patch.eco_qos {
                set_eco_qos_raw(self.raw, eco)?;
                applied_eco = true;
            }
            if let Some(mp) = patch.memory_priority {
                set_memory_priority_raw(self.raw, mp)?;
                applied_mem_prio = true;
            }
            if let Some(iop) = patch.io_priority {
                set_io_priority_raw(self.raw, iop)?;
                applied_io_prio = true;
            }
            Ok(())
        })();

        if let Err(err) = res {
            let mut rollback_err: Option<SysError> = None;
            if applied_io_prio {
                if let Some(orig_io) = saved.io_priority {
                    if let Err(e) = set_io_priority_raw(self.raw, orig_io) {
                        rollback_err.get_or_insert(e);
                    }
                }
            }
            if applied_mem_prio {
                if let Some(orig_mp) = saved.memory_priority {
                    if let Err(e) = set_memory_priority_raw(self.raw, orig_mp) {
                        rollback_err.get_or_insert(e);
                    }
                }
            }
            if applied_eco {
                if let Some(orig_pt) = saved.power_throttling {
                    if let Err(e) = write_power_throttling_raw(self.raw, orig_pt) {
                        rollback_err.get_or_insert(e);
                    }
                }
            }
            if applied_affinity {
                if let Some(orig_mask) = saved.affinity_mask {
                    if let Err(e) = set_affinity_raw(self.raw, orig_mask) {
                        rollback_err.get_or_insert(e);
                    }
                }
            }
            if applied_cpu_sets {
                if let Err(e) = set_cpu_sets_raw(self.raw, &saved.default_cpu_sets) {
                    rollback_err.get_or_insert(e);
                }
            }
            if applied_prio {
                if let Err(e) = set_priority_raw(self.raw, saved.priority) {
                    rollback_err.get_or_insert(e);
                }
            }
            if let Some(rb) = rollback_err {
                return Err(SysError::PartialRollbackFailed {
                    primary: Box::new(err),
                    rollback: Box::new(rb),
                    saved: Box::new(saved),
                    mutated: ResourceRestoreMask {
                        priority: applied_prio,
                        cores: applied_cpu_sets,
                        power_throttling: applied_eco,
                        memory_priority: applied_mem_prio,
                        io_priority: applied_io_prio,
                    },
                });
            }
            return Err(err);
        }

        let _ = &self.owned;
        Ok(saved)
    }

    /// Reads live working-set RAM (in bytes) directly on this verified process handle.
    pub fn working_set_bytes(&self) -> SysResult<u64> {
        let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { core::mem::zeroed() };
        pmc.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = unsafe {
            GetProcessMemoryInfo(
                self.raw,
                &mut pmc,
                size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            )
        };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "GetProcessMemoryInfo",
                code: unsafe { GetLastError() },
            });
        }
        Ok(pmc.WorkingSetSize as u64)
    }

    /// Trims working-set RAM on this verified process handle via `K32EmptyWorkingSet`.
    pub fn trim_working_set(&self) -> SysResult<()> {
        let ok = unsafe { K32EmptyWorkingSet(self.raw) };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "K32EmptyWorkingSet",
                code: unsafe { GetLastError() },
            });
        }
        Ok(())
    }
}

/// Queries the exact `creation_time_100ns` for `pid` via `GetProcessTimes`.
pub fn query_process_creation_time(pid: u32) -> SysResult<i64> {
    with_process_handle(
        pid,
        PROCESS_QUERY_LIMITED_INFORMATION,
        read_creation_time_raw,
    )
}

/// Opens `(pid, expected_creation_time_100ns)` with Zero-TOCTOU verification, snapshots its
/// pre-intervention attributes, and applies `patch` transactionally with automatic rollback.
pub fn apply_verified_controls(
    pid: u32,
    expected_creation_time_100ns: i64,
    patch: &ProcessControlPatch<'_>,
) -> SysResult<SavedProcessState> {
    let handle = VerifiedProcessHandle::open_verified(
        pid,
        expected_creation_time_100ns,
        PROCESS_SET_INFORMATION,
    )?;
    handle.apply_transactional(patch)
}

/// Faithfully restores ONLY the exact OS resources indicated by `mask` (plus `saved.affinity_mask`
/// when present) on a verified process identity (`B01`, `B02`).
pub fn restore_verified_controls(
    pid: u32,
    expected_creation_time_100ns: i64,
    saved: &SavedProcessState,
    mask: ResourceRestoreMask,
) -> SysResult<()> {
    let handle = VerifiedProcessHandle::open_verified(
        pid,
        expected_creation_time_100ns,
        PROCESS_SET_INFORMATION,
    )?;
    if mask.priority {
        set_priority_raw(handle.raw, saved.priority)?;
    }
    if mask.cores {
        set_cpu_sets_raw(handle.raw, &saved.default_cpu_sets)?;
    }
    if let Some(aff) = saved.affinity_mask {
        set_affinity_raw(handle.raw, aff)?;
    }
    if mask.power_throttling {
        if let Some(orig_pt) = saved.power_throttling {
            write_power_throttling_raw(handle.raw, orig_pt)?;
        } else {
            set_eco_qos_raw(handle.raw, EcoQosState::Default)?;
        }
    }
    if mask.memory_priority {
        if let Some(orig_mp) = saved.memory_priority {
            set_memory_priority_raw(handle.raw, orig_mp)?;
        }
    }
    if mask.io_priority {
        if let Some(orig_io) = saved.io_priority {
            set_io_priority_raw(handle.raw, orig_io)?;
        }
    }
    let _ = &handle.owned;
    Ok(())
}

/// Opens `(pid, expected_creation_time_100ns)` with Zero-TOCTOU verification, refuses live
/// `PriorityClass::Realtime` processes directly on the verified kernel handle (closing stale-snapshot
/// TOCTOU), and otherwise applies `patch` transactionally with automatic rollback.
/// Returns `Ok(None)` iff the process's live kernel priority is `Realtime`.
pub fn apply_verified_controls_non_realtime(
    pid: u32,
    expected_creation_time_100ns: i64,
    patch: &ProcessControlPatch<'_>,
) -> SysResult<Option<SavedProcessState>> {
    let handle = VerifiedProcessHandle::open_verified(
        pid,
        expected_creation_time_100ns,
        PROCESS_SET_INFORMATION,
    )?;
    if read_priority_raw(handle.raw)? == PriorityClass::Realtime {
        return Ok(None);
    }
    handle.apply_transactional(patch).map(Some)
}

/// Faithfully restores ONLY the exact OS resources indicated by `mask` on a verified process
/// identity, preserving any external administrator promotion to `Realtime` (`B02`).
pub fn restore_verified_controls_preserving_realtime(
    pid: u32,
    expected_creation_time_100ns: i64,
    saved: &SavedProcessState,
    mut mask: ResourceRestoreMask,
) -> SysResult<()> {
    let handle = VerifiedProcessHandle::open_verified(
        pid,
        expected_creation_time_100ns,
        PROCESS_SET_INFORMATION,
    )?;
    if mask.priority
        && saved.priority != PriorityClass::Realtime
        && read_priority_raw(handle.raw).ok() == Some(PriorityClass::Realtime)
    {
        mask.priority = false;
    }
    if mask.priority {
        set_priority_raw(handle.raw, saved.priority)?;
    }
    if mask.cores {
        set_cpu_sets_raw(handle.raw, &saved.default_cpu_sets)?;
    }
    if let Some(aff) = saved.affinity_mask {
        set_affinity_raw(handle.raw, aff)?;
    }
    if mask.power_throttling {
        if let Some(orig_pt) = saved.power_throttling {
            write_power_throttling_raw(handle.raw, orig_pt)?;
        } else {
            set_eco_qos_raw(handle.raw, EcoQosState::Default)?;
        }
    }
    if mask.memory_priority {
        if let Some(orig_mp) = saved.memory_priority {
            set_memory_priority_raw(handle.raw, orig_mp)?;
        }
    }
    if mask.io_priority {
        if let Some(orig_io) = saved.io_priority {
            set_io_priority_raw(handle.raw, orig_io)?;
        }
    }
    let _ = &handle.owned;
    Ok(())
}

/// Trims working-set RAM only after proving `(pid, expected_creation_time_100ns)` identity.
pub fn trim_verified_working_set(pid: u32, expected_creation_time_100ns: i64) -> SysResult<()> {
    let handle =
        VerifiedProcessHandle::open_verified(pid, expected_creation_time_100ns, PROCESS_SET_QUOTA)?;
    handle.trim_working_set()
}

/// Trims working-set RAM on a single Zero-TOCTOU verified handle and returns
/// `(rss_before_bytes, rss_after_bytes)` measured directly on that same handle.
pub fn trim_verified_working_set_measured(
    pid: u32,
    expected_creation_time_100ns: i64,
) -> SysResult<(u64, u64)> {
    let handle =
        VerifiedProcessHandle::open_verified(pid, expected_creation_time_100ns, PROCESS_SET_QUOTA)?;
    let before = handle.working_set_bytes()?;
    handle.trim_working_set()?;
    let after = handle.working_set_bytes().unwrap_or(before);
    Ok((before, after))
}

#[cfg(test)]
mod tests {
    use super::{
        apply_verified_controls, query_process_creation_time, restore_verified_controls,
        EcoQosState, PriorityClass, ProcessControlPatch,
    };
    use crate::process_qos::{IoPriorityHint, MemoryPriorityLevel};
    use crate::SysError;

    #[test]
    fn verified_process_handle_rejects_mismatched_creation_time_and_round_trips() {
        let _lock = crate::SELF_QOS_TEST_LOCK
            .lock()
            .expect("self qos test lock");
        let my_pid = std::process::id();
        let real_ct = query_process_creation_time(my_pid).expect("creation time");
        let self_handle = super::VerifiedProcessHandle::open_verified(my_pid, real_ct, 0)
            .expect("open verified self handle");
        assert!(
            self_handle.working_set_bytes().expect("self working set") > 0,
            "verified handle must report non-zero working set"
        );
        let bogus_patch = ProcessControlPatch {
            priority: Some(PriorityClass::BelowNormal),
            ..Default::default()
        };
        let err = apply_verified_controls(my_pid, real_ct.wrapping_add(1), &bogus_patch)
            .expect_err("must reject recycled PID with wrong creation_time");
        assert!(matches!(err, SysError::IdentityMismatch { .. }));

        let saved = apply_verified_controls(
            my_pid,
            real_ct,
            &ProcessControlPatch {
                priority: Some(PriorityClass::BelowNormal),
                cpu_sets: None,
                affinity_mask: None,
                eco_qos: Some(EcoQosState::Enabled),
                memory_priority: Some(MemoryPriorityLevel::Low),
                io_priority: Some(IoPriorityHint::Low),
            },
        )
        .expect("apply transactional multi-resource patch");
        assert!(saved.power_throttling.is_some());
        assert!(saved.memory_priority.is_some());
        assert!(saved.io_priority.is_some());
        restore_verified_controls(
            my_pid,
            real_ct,
            &saved,
            crate::ResourceRestoreMask {
                priority: true,
                cores: false,
                power_throttling: true,
                memory_priority: true,
                io_priority: true,
            },
        )
        .expect("restore verified multi-resource controls");
    }
}
