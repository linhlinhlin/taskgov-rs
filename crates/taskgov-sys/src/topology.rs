//! Logical CPU topology & hybrid P-core / E-core discovery via `GetSystemCpuSetInformation`.

use core::ptr;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_INSUFFICIENT_BUFFER};
use windows_sys::Win32::System::SystemInformation::{
    CpuSetInformation, GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION,
};

use crate::{SysError, SysResult};

/// Classification of a logical processor on homogeneous vs. hybrid CPUs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreTier {
    /// Uniform CPU architecture (all cores have the same `EfficiencyClass`).
    Uniform,
    /// Efficiency core (lowest `EfficiencyClass` on a hybrid CPU).
    Efficiency,
    /// Performance core (higher `EfficiencyClass` on a hybrid CPU).
    Performance,
}

/// Logical CPU Set descriptor needed for telemetry and Phase 2 Core Placement (`SetProcessDefaultCpuSets`).
#[derive(Debug, Clone, Copy)]
pub struct LogicalCoreInfo {
    pub cpu_set_id: u32,
    pub group: u16,
    pub logical_processor_index: u8,
    pub core_index: u8,
    pub last_level_cache_index: u8,
    pub numa_node_index: u8,
    pub efficiency_class: u8,
    pub parked: bool,
    pub tier: CoreTier,
}

/// Queries Windows CPU Set topology and classifies P-cores vs. E-cores using `EfficiencyClass`.
pub fn query_cpu_topology() -> SysResult<Vec<LogicalCoreInfo>> {
    let mut required_len: u32 = 0;
    let ok = unsafe {
        GetSystemCpuSetInformation(
            ptr::null_mut(),
            0,
            &mut required_len,
            ptr::null_mut(),
            0,
        )
    };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        if err != ERROR_INSUFFICIENT_BUFFER {
            return Err(SysError::Win32 {
                api: "GetSystemCpuSetInformation(size)",
                code: err,
            });
        }
    }

    if required_len == 0 {
        return Ok(Vec::new());
    }

    let mut buf = vec![0u8; required_len as usize];
    let mut returned_len: u32 = 0;
    let ok = unsafe {
        GetSystemCpuSetInformation(
            buf.as_mut_ptr() as *mut SYSTEM_CPU_SET_INFORMATION,
            buf.len() as u32,
            &mut returned_len,
            ptr::null_mut(),
            0,
        )
    };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetSystemCpuSetInformation",
            code: unsafe { GetLastError() },
        });
    }

    let mut cores = Vec::new();
    let mut offset: usize = 0;
    let total = (returned_len as usize).min(buf.len());

    while offset + core::mem::size_of::<SYSTEM_CPU_SET_INFORMATION>() <= total {
        let info = unsafe {
            &*(buf.as_ptr().add(offset) as *const SYSTEM_CPU_SET_INFORMATION)
        };
        if info.Size == 0 {
            break;
        }
        if info.Type == CpuSetInformation {
            let cs = unsafe { info.Anonymous.CpuSet };
            let flags = unsafe { cs.Anonymous1.AllFlags };
            let parked = (flags & 0x01) != 0;

            cores.push(LogicalCoreInfo {
                cpu_set_id: cs.Id,
                group: cs.Group,
                logical_processor_index: cs.LogicalProcessorIndex,
                core_index: cs.CoreIndex,
                last_level_cache_index: cs.LastLevelCacheIndex,
                numa_node_index: cs.NumaNodeIndex,
                efficiency_class: cs.EfficiencyClass,
                parked,
                tier: CoreTier::Uniform,
            });
        }
        offset = offset.saturating_add(info.Size as usize);
    }

    if let (Some(min_eff), Some(max_eff)) = (
        cores.iter().map(|c| c.efficiency_class).min(),
        cores.iter().map(|c| c.efficiency_class).max(),
    ) {
        if min_eff != max_eff {
            for c in &mut cores {
                c.tier = if c.efficiency_class == min_eff {
                    CoreTier::Efficiency
                } else {
                    CoreTier::Performance
                };
            }
        }
    }

    Ok(cores)
}
