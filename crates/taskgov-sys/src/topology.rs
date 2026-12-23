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
        GetSystemCpuSetInformation(ptr::null_mut(), 0, &mut required_len, ptr::null_mut(), 0)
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
        let info = unsafe { &*(buf.as_ptr().add(offset) as *const SYSTEM_CPU_SET_INFORMATION) };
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

/// Strategy used to partition CPU cores between interactive foreground work and background hogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartitionMode {
    /// Hybrid P-core / E-core CPU: reserve P-cores for interactive, confine hogs to E-cores.
    HybridPE,
    /// Uniform multi-core / SMT CPU: reserve one complete physical core (all SMT siblings)
    /// for interactive responsiveness and confine hogs to the remaining C-1 physical cores.
    UniformSmtReserve,
    /// Single physical core: spatial core partitioning is impossible.
    SingleCoreNone,
}

/// Hardware-universal CPU Set partition derived from `GetSystemCpuSetInformation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopologyPartition {
    pub mode: PartitionMode,
    pub physical_core_count: usize,
    pub interactive_core_ids: Vec<u32>,
    pub background_pool_ids: Vec<u32>,
}

impl TopologyPartition {
    /// Computes the optimal disjoint `(interactive_core_ids, background_pool_ids)` partition
    /// across both hybrid P/E-core CPUs and uniform multi-core SMT CPUs.
    ///
    /// On uniform SMT CPUs (e.g. 4C/8T Core i5-10300H), reserves the **last** unparked physical
    /// core (and ALL of its SMT siblings) for interactive latency isolation, avoiding Core 0
    /// ISR/DPC noise while keeping C-1 physical cores (75%+ throughput) for background work.
    pub fn from_cores(cores: &[LogicalCoreInfo]) -> Self {
        let mut physical_keys: Vec<(u16, u8)> = Vec::new();
        for c in cores {
            let key = (c.group, c.core_index);
            if !physical_keys.contains(&key) {
                physical_keys.push(key);
            }
        }
        physical_keys.sort_unstable();
        let physical_core_count = physical_keys.len();

        let p_ids: Vec<u32> = cores
            .iter()
            .filter(|c| c.tier == CoreTier::Performance)
            .map(|c| c.cpu_set_id)
            .collect();
        let e_ids: Vec<u32> = cores
            .iter()
            .filter(|c| c.tier == CoreTier::Efficiency)
            .map(|c| c.cpu_set_id)
            .collect();

        if !p_ids.is_empty() && !e_ids.is_empty() {
            return Self {
                mode: PartitionMode::HybridPE,
                physical_core_count,
                interactive_core_ids: p_ids,
                background_pool_ids: e_ids,
            };
        }

        if physical_core_count < 2 {
            return Self {
                mode: PartitionMode::SingleCoreNone,
                physical_core_count,
                interactive_core_ids: cores.iter().map(|c| c.cpu_set_id).collect(),
                background_pool_ids: Vec::new(),
            };
        }

        // Uniform multi-core CPU: pick the last unparked physical core (avoiding Core 0 ISR/DPC)
        // and reserve ALL of its SMT siblings so zero background thread shares its L1/L2/ROB.
        let unparked_phys: Vec<(u16, u8)> = physical_keys
            .iter()
            .copied()
            .filter(|&(g, ci)| {
                cores
                    .iter()
                    .any(|c| c.group == g && c.core_index == ci && !c.parked)
            })
            .collect();

        let Some(reserve_key) = unparked_phys
            .last()
            .copied()
            .or_else(|| physical_keys.last().copied())
        else {
            return Self {
                mode: PartitionMode::SingleCoreNone,
                physical_core_count,
                interactive_core_ids: cores.iter().map(|c| c.cpu_set_id).collect(),
                background_pool_ids: Vec::new(),
            };
        };

        let mut interactive_core_ids = Vec::new();
        let mut background_pool_ids = Vec::new();
        for c in cores {
            if (c.group, c.core_index) == reserve_key {
                interactive_core_ids.push(c.cpu_set_id);
            } else {
                background_pool_ids.push(c.cpu_set_id);
            }
        }

        Self {
            mode: PartitionMode::UniformSmtReserve,
            physical_core_count,
            interactive_core_ids,
            background_pool_ids,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CoreTier, LogicalCoreInfo, PartitionMode, TopologyPartition};

    fn make_core(
        id: u32,
        core_idx: u8,
        logical_idx: u8,
        eff: u8,
        tier: CoreTier,
    ) -> LogicalCoreInfo {
        LogicalCoreInfo {
            cpu_set_id: id,
            group: 0,
            logical_processor_index: logical_idx,
            core_index: core_idx,
            last_level_cache_index: 0,
            numa_node_index: 0,
            efficiency_class: eff,
            parked: false,
            tier,
        }
    }

    #[test]
    fn uniform_4c8t_reserves_complete_smt_physical_core() {
        let cores = vec![
            make_core(256, 0, 0, 0, CoreTier::Uniform),
            make_core(257, 0, 1, 0, CoreTier::Uniform),
            make_core(258, 2, 2, 0, CoreTier::Uniform),
            make_core(259, 2, 3, 0, CoreTier::Uniform),
            make_core(260, 4, 4, 0, CoreTier::Uniform),
            make_core(261, 4, 5, 0, CoreTier::Uniform),
            make_core(262, 6, 6, 0, CoreTier::Uniform),
            make_core(263, 6, 7, 0, CoreTier::Uniform),
        ];
        let part = TopologyPartition::from_cores(&cores);
        assert_eq!(part.mode, PartitionMode::UniformSmtReserve);
        assert_eq!(part.physical_core_count, 4);
        assert_eq!(part.interactive_core_ids, vec![262, 263]);
        assert_eq!(part.background_pool_ids, vec![256, 257, 258, 259, 260, 261]);
        // Strictly disjoint
        for id in &part.interactive_core_ids {
            assert!(!part.background_pool_ids.contains(id));
        }
    }

    #[test]
    fn hybrid_cpu_partitions_p_vs_e_cores() {
        let cores = vec![
            make_core(256, 0, 0, 1, CoreTier::Performance),
            make_core(257, 0, 1, 1, CoreTier::Performance),
            make_core(258, 2, 2, 0, CoreTier::Efficiency),
            make_core(259, 3, 3, 0, CoreTier::Efficiency),
        ];
        let part = TopologyPartition::from_cores(&cores);
        assert_eq!(part.mode, PartitionMode::HybridPE);
        assert_eq!(part.interactive_core_ids, vec![256, 257]);
        assert_eq!(part.background_pool_ids, vec![258, 259]);
    }
}
