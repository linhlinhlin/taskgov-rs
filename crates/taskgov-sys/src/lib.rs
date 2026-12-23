//! `taskgov-sys`: Isolated `unsafe` boundary for Win32 and NT API calls.
//!
//! All Win32 handles are wrapped in RAII types ([`OwnedHandle`], [`OwnedWctSession`])
//! so handles are deterministically released on `Drop` without leaks during 24/7 operation.

#![cfg(target_os = "windows")]

pub mod actuator;
mod actuator_ops;
pub mod app_meta;
pub mod gpu;
pub mod handle;
pub mod handles_api;
pub mod hwnd_probe;
pub mod ipc;
pub mod memory;
pub mod native_gui;
pub mod network;
mod nt_types;
pub mod power_plan;
pub mod proc_actions;
pub mod process;
pub mod process_qos;
pub mod service;
pub mod services_enum;
pub mod startup;
pub mod timer;
pub mod topology;
pub mod wait_chain;
pub mod win_event;

use thiserror::Error;

/// Independent per-resource restoration ownership mask (`B01`, `B02`).
///
/// Ensures TaskGov-RS restores ONLY the exact OS attributes it mutated and never clobbers
/// unrelated application memory/I/O priority changes or administrator Realtime promotions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResourceRestoreMask {
    pub priority: bool,
    pub cores: bool,
    pub power_throttling: bool,
    pub memory_priority: bool,
    pub io_priority: bool,
}

impl ResourceRestoreMask {
    pub const fn any(self) -> bool {
        self.priority
            || self.cores
            || self.power_throttling
            || self.memory_priority
            || self.io_priority
    }
}

#[cfg(test)]
pub(crate) static SELF_QOS_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) static GDI_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Errors originating from Win32 or NT system calls.
#[derive(Debug, Error)]
pub enum SysError {
    #[error("Win32 API `{api}` failed with error code {code:#010x}")]
    Win32 { api: &'static str, code: u32 },

    #[error("NT API `{api}` failed with NTSTATUS {status:#010x}")]
    NtStatus { api: &'static str, status: i32 },

    #[error("Invalid or null handle returned by `{api}`")]
    InvalidHandle { api: &'static str },

    #[error("PID {pid} identity mismatch (possible PID reuse): expected creation_time={expected_creation_time}, actual={actual_creation_time}")]
    IdentityMismatch {
        pid: u32,
        expected_creation_time: i64,
        actual_creation_time: i64,
    },

    #[error(
        "NT query `{api}` exceeded TigerStyle safety buffer limit ({requested} > {max} bytes)"
    )]
    BufferLimitExceeded {
        api: &'static str,
        requested: usize,
        max: usize,
    },

    #[error("IPC frame size {len} exceeds maximum bound {max} bytes")]
    IpcFrameTooLarge { len: usize, max: usize },

    #[error("Transactional mutation failed ({primary}) AND rollback also failed ({rollback})")]
    PartialRollbackFailed {
        primary: Box<SysError>,
        rollback: Box<SysError>,
        saved: Box<SavedProcessState>,
        mutated: ResourceRestoreMask,
    },
}

pub type SysResult<T> = Result<T, SysError>;

impl SysError {
    /// Returns `true` if the error represents Windows `ERROR_ACCESS_DENIED` (5)
    /// or `STATUS_ACCESS_DENIED` (`0xC0000022`), e.g. for PPL/anti-cheat/elevated processes.
    /// Deliberately returns `false` for `PartialRollbackFailed` so callers never mistake an
    /// uncommitted partial OS mutation for a clean access denial.
    pub const fn is_access_denied(&self) -> bool {
        match self {
            Self::Win32 { code, .. } => *code == 5,
            Self::NtStatus { status, .. } => *status == (0xC000_0022u32 as i32),
            Self::InvalidHandle { .. }
            | Self::IdentityMismatch { .. }
            | Self::BufferLimitExceeded { .. }
            | Self::IpcFrameTooLarge { .. }
            | Self::PartialRollbackFailed { .. } => false,
        }
    }

    /// Returns `true` when the failure stems from a recycled PID identity mismatch.
    pub const fn is_identity_mismatch(&self) -> bool {
        matches!(self, Self::IdentityMismatch { .. })
    }
}

pub use actuator::{
    apply_verified_controls, apply_verified_controls_non_realtime, get_process_default_cpu_sets,
    get_process_priority, query_process_creation_time, restore_verified_controls,
    restore_verified_controls_preserving_realtime, set_current_thread_above_normal,
    set_process_affinity_mask, set_process_default_cpu_sets, set_process_eco_qos,
    set_process_priority, trim_process_working_set, trim_verified_working_set,
    trim_verified_working_set_measured, EcoQosState, PriorityClass, ProcessControlPatch,
    SavedProcessState, VerifiedProcessHandle,
};
pub use app_meta::{
    extract_exe_icon_rgba, open_file_location, query_exe_file_description, query_per_core_times,
    query_system_uptime_secs, terminate_verified_process_non_realtime,
    validate_explorer_target_path, CoreTimesRaw, TerminateOutcome,
};
pub use power_plan::{get_active_power_scheme, set_active_power_scheme, PowerSchemeGuid};
pub use proc_actions::{
    query_verified_affinity_masks, sanitize_dump_stem, set_verified_affinity_mask_non_realtime,
    write_verified_minidump,
};
pub use process_qos::{IoPriorityHint, MemoryPriorityLevel, PowerThrottlingRaw};

pub use gpu::{GpuMonitor, GpuTelemetryRaw};
pub use handle::{enable_debug_privilege, OwnedHandle};
pub use handles_api::{enumerate_handles, query_object_type_names, RawHandleEntry};
pub use hwnd_probe::HwndLatencyProbe;
pub use ipc::{
    foreground_relay_pipe_for, pipe_request, read_frame, write_frame, NamedPipeServer,
    DEFAULT_FG_RELAY_PIPE_NAME, DEFAULT_PIPE_NAME, MAX_IPC_FRAME_BYTES, SDDL_FG_RELAY_PIPE,
};
pub use memory::{
    query_self_metrics, query_system_memory, query_system_times, SelfProcessMetrics,
    SystemMemoryRaw, SystemTimesRaw,
};
pub use native_gui::{
    current_gdi_object_count, detect_windows_light_theme, detect_windows_ui_vietnamese, DrawOp,
    FontTier, GuiEvent, NativeWindow, Rgb,
};
pub use network::{
    enumerate_network_ports, query_network_counters, NetworkCountersRaw, PortProtocol,
    RawPortEntry, TcpState,
};
pub use process::{
    get_foreground_pid, query_process_image_path, query_process_threads_only,
    query_processes_and_threads, query_processes_filtered_threads, query_processes_with_options,
    RawProcessEntry, RawThreadEntry,
};
pub use service::{
    install_ctrl_c_flag, install_service, query_service_status, run_service_dispatcher,
    uninstall_service, ServiceState, ServiceStatusReporter, DEFAULT_SERVICE_DISPLAY,
    DEFAULT_SERVICE_NAME,
};
pub use services_enum::{
    control_windows_service, enumerate_windows_services, is_protected_windows_service,
    RawServiceEntry, ServiceControlAction,
};
pub use startup::{
    enumerate_startup_apps, estimate_startup_impact, parse_startup_approved_enabled,
    set_startup_item_enabled, RawStartupEntry, StartupScope,
};
pub use timer::{HighResTimer, NamedMutex, QpcClock};
pub use topology::{
    query_cpu_topology, CoreTier, LogicalCoreInfo, PartitionMode, TopologyPartition,
};
pub use wait_chain::{
    query_thread_wait_chain, query_thread_wait_chain_fast, OwnedWctSession, RawWaitChainNode,
    RawWaitChainReport,
};
pub use win_event::ForegroundEventWatcher;
