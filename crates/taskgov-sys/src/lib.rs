//! `taskgov-sys`: Isolated `unsafe` boundary for Win32 and NT API calls.
//!
//! All Win32 handles are wrapped in RAII types ([`OwnedHandle`], [`OwnedWctSession`])
//! so handles are deterministically released on `Drop` without leaks during 24/7 operation.

#![cfg(target_os = "windows")]

pub mod actuator;
pub mod gpu;
pub mod handle;
pub mod handles_api;
pub mod memory;
pub mod network;
mod nt_types;
pub mod process;
pub mod topology;
pub mod wait_chain;

use thiserror::Error;

/// Errors originating from Win32 or NT system calls.
#[derive(Debug, Error)]
pub enum SysError {
    #[error("Win32 API `{api}` failed with error code {code:#010x}")]
    Win32 { api: &'static str, code: u32 },

    #[error("NT API `{api}` failed with NTSTATUS {status:#010x}")]
    NtStatus { api: &'static str, status: i32 },

    #[error("Invalid or null handle returned by `{api}`")]
    InvalidHandle { api: &'static str },
}

pub type SysResult<T> = Result<T, SysError>;

impl SysError {
    /// Returns `true` if the error represents Windows `ERROR_ACCESS_DENIED` (5)
    /// or `STATUS_ACCESS_DENIED` (`0xC0000022`), e.g. for PPL/anti-cheat/elevated processes.
    pub const fn is_access_denied(&self) -> bool {
        match self {
            Self::Win32 { code, .. } => *code == 5,
            Self::NtStatus { status, .. } => *status == (0xC000_0022u32 as i32),
            Self::InvalidHandle { .. } => false,
        }
    }
}

pub use actuator::{
    get_active_power_scheme, get_process_default_cpu_sets, get_process_priority,
    set_active_power_scheme, set_process_affinity_mask, set_process_default_cpu_sets,
    set_process_eco_qos, set_process_priority, trim_process_working_set, EcoQosState,
    PowerSchemeGuid, PriorityClass,
};

pub use gpu::{GpuMonitor, GpuTelemetryRaw};
pub use handle::{enable_debug_privilege, OwnedHandle};
pub use handles_api::{enumerate_handles, query_object_type_names, RawHandleEntry};
pub use memory::{
    query_self_metrics, query_system_memory, query_system_times, SelfProcessMetrics,
    SystemMemoryRaw, SystemTimesRaw,
};
pub use network::{
    enumerate_network_ports, query_network_counters, NetworkCountersRaw, PortProtocol,
    RawPortEntry, TcpState,
};
pub use process::{
    get_foreground_pid, query_process_image_path, query_processes_and_threads,
    query_processes_with_options, RawProcessEntry, RawThreadEntry,
};
pub use topology::{query_cpu_topology, CoreTier, LogicalCoreInfo};
pub use wait_chain::{
    query_thread_wait_chain, OwnedWctSession, RawWaitChainNode, RawWaitChainReport,
};
