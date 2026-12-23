//! Serializable telemetry models shared across CLI, GUI, IPC, and MCP layers.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use taskgov_sys::{CoreTier, PartitionMode, PortProtocol, TcpState};

use crate::conformal::ConformalLatencySnapshot;
use crate::lavd::LavdTelemetry;
use crate::wct_graph::WctDependencyGraph;

/// Unique identity of a Windows process instance.
///
/// Windows aggressively recycles PIDs, so combining `pid` with `creation_time_100ns`
/// prevents stale parent-child links or misattributed CPU deltas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub creation_time_100ns: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadSnapshot {
    pub tid: u32,
    pub priority: i32,
    pub base_priority: i32,
    pub context_switches: u32,
    pub state: Cow<'static, str>,
    pub wait_reason: Cow<'static, str>,
    pub cpu_time_ms: u64,
}

/// Zero-syscall aggregate count of Windows NT thread states & wait queues.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadStateSummary {
    pub total: u32,
    pub running: u32,
    pub ready: u32,
    pub waiting_sync: u32,
    pub waiting_delay: u32,
    pub waiting_io: u32,
    pub suspended: u32,
    pub other: u32,
}

impl ThreadStateSummary {
    pub fn accumulate(&mut self, other: Self) {
        self.total = self.total.saturating_add(other.total);
        self.running = self.running.saturating_add(other.running);
        self.ready = self.ready.saturating_add(other.ready);
        self.waiting_sync = self.waiting_sync.saturating_add(other.waiting_sync);
        self.waiting_delay = self.waiting_delay.saturating_add(other.waiting_delay);
        self.waiting_io = self.waiting_io.saturating_add(other.waiting_io);
        self.suspended = self.suspended.saturating_add(other.suspended);
        self.other = self.other.saturating_add(other.other);
    }
}

/// Utilization of a single GPU engine class (`3D`, `Copy`, `VideoDecode`, `Compute`, ...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuEngineUsage {
    pub name: String,
    pub utilization_percent: f32,
}

/// On-demand full Thread-State, Wait-Chain, and CPU Affinity diagnostic snapshot for one process.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessWaitDetail {
    pub pid: u32,
    pub process_name: String,
    pub state_summary: ThreadStateSummary,
    pub threads: Vec<ThreadSnapshot>,
    pub wait_chains: Vec<WaitChainReport>,
    pub deadlock_count: usize,
    pub blocked_count: usize,
    pub affinity_mask: Option<u64>,
    pub system_affinity_mask: Option<u64>,
    #[serde(default)]
    pub affinity_mask_hex: Option<String>,
    #[serde(default)]
    pub system_affinity_mask_hex: Option<String>,
}

/// Serializable Windows Startup application entry (Registry Run + Startup folders).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupAppEntry {
    pub name: String,
    pub command: String,
    pub scope: String,
    pub location: String,
    pub enabled: bool,
    pub impact_hint: String,
}

/// Serializable Windows Service Control Manager (SCM) row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsServiceEntry {
    pub service_name: String,
    pub display_name: String,
    pub state: String,
    pub pid: Option<u32>,
    pub can_stop: bool,
    pub protected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessSnapshot {
    pub identity: ProcessIdentity,
    pub parent_pid: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    pub session_id: u32,
    pub base_priority: i32,
    pub cpu_percent: f32,
    #[serde(default)]
    pub gpu_percent: f32,
    #[serde(default)]
    pub gpu_dedicated_bytes: u64,
    #[serde(default)]
    pub gpu_shared_bytes: u64,
    pub working_set_bytes: u64,
    pub peak_working_set_bytes: u64,
    pub private_bytes: u64,
    pub page_fault_count: u32,
    #[serde(default)]
    pub page_fault_rate_per_sec: f64,
    pub handle_count: u32,
    pub thread_count: u32,
    #[serde(default)]
    pub thread_states: ThreadStateSummary,
    pub io_read_bytes_per_sec: u64,
    pub io_write_bytes_per_sec: u64,
    pub is_foreground: bool,
    /// Zero-syscall `WinLAVD` latency-criticality classification inferred from kernel thread counters.
    #[serde(default)]
    pub lavd: LavdTelemetry,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<ThreadSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppGroupSummary {
    pub name: String,
    pub process_count: usize,
    pub pids: Vec<u32>,
    pub total_cpu_percent: f32,
    pub total_working_set_bytes: u64,
    pub total_private_bytes: u64,
    pub total_handles: u32,
    pub total_threads: u32,
    pub has_foreground: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandleEntry {
    pub handle_value: usize,
    pub object_type_index: u16,
    pub granted_access: u32,
    pub handle_attributes: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandleTypeCount {
    pub type_index: u16,
    pub type_name: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandleSummary {
    pub pid: u32,
    pub total_handles: usize,
    /// Counts grouped by kernel object type (resolved to human-readable names like `File`, `Event`, `Mutant`),
    /// sorted descending by count.
    pub by_type: Vec<HandleTypeCount>,
    pub sample_entries: Vec<HandleEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaitChainNode {
    pub object_type: String,
    pub object_status: String,
    pub process_id: Option<u32>,
    pub thread_id: Option<u32>,
    pub wait_time: Option<u32>,
    pub context_switches: Option<u32>,
    pub lock_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaitChainReport {
    pub thread_id: u32,
    pub is_deadlock_cycle: bool,
    pub nodes: Vec<WaitChainNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortEntry {
    pub protocol: String,
    pub local_addr: String,
    pub local_port: u16,
    pub remote_addr: Option<String>,
    pub remote_port: Option<u16>,
    pub state: Option<String>,
    pub pid: u32,
    pub process_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreTierDto {
    Uniform,
    Efficiency,
    Performance,
}

impl From<CoreTier> for CoreTierDto {
    fn from(value: CoreTier) -> Self {
        match value {
            CoreTier::Uniform => Self::Uniform,
            CoreTier::Efficiency => Self::Efficiency,
            CoreTier::Performance => Self::Performance,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogicalCoreDto {
    pub cpu_set_id: u32,
    pub group: u16,
    pub logical_index: u8,
    pub core_index: u8,
    pub numa_node: u8,
    pub efficiency_class: u8,
    pub parked: bool,
    pub tier: CoreTierDto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartitionModeDto {
    HybridPE,
    UniformSmtReserve,
    SingleCoreNone,
}

impl From<PartitionMode> for PartitionModeDto {
    fn from(value: PartitionMode) -> Self {
        match value {
            PartitionMode::HybridPE => Self::HybridPE,
            PartitionMode::UniformSmtReserve => Self::UniformSmtReserve,
            PartitionMode::SingleCoreNone => Self::SingleCoreNone,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologyPartitionDto {
    pub mode: PartitionModeDto,
    pub physical_core_count: usize,
    pub interactive_core_ids: Vec<u32>,
    pub background_pool_ids: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CpuTopologySnapshot {
    pub logical_count: usize,
    pub is_hybrid: bool,
    pub performance_core_count: usize,
    pub efficiency_core_count: usize,
    pub partition: TopologyPartitionDto,
    pub cores: Vec<LogicalCoreDto>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SelfKpiSnapshot {
    pub cpu_percent: f32,
    pub rss_bytes: u64,
    pub peak_rss_bytes: u64,
    pub private_bytes: u64,
    pub handle_count: u32,
}

/// Fixed-size sample pushed into the telemetry ring buffer at each polling interval.
///
/// Covers all 5 core system dimensions: CPU, RAM, Disk/Process I/O, Network RX/TX, and GPU.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SystemTelemetrySample {
    pub timestamp_unix_ms: u64,
    pub total_cpu_percent: f32,
    pub memory_load_percent: u32,
    pub total_phys_bytes: u64,
    pub used_phys_bytes: u64,
    pub total_io_read_bps: u64,
    pub total_io_write_bps: u64,
    pub net_rx_bps: u64,
    pub net_tx_bps: u64,
    pub gpu_percent: Option<f32>,
    pub gpu_dedicated_used_bytes: Option<u64>,
    pub gpu_shared_used_bytes: Option<u64>,
    pub process_count: usize,
    pub thread_count: usize,
    pub handle_count: u64,
    pub foreground_pid: Option<u32>,
    #[serde(default)]
    pub conformal_latency: Option<ConformalLatencySnapshot>,
    pub self_kpi: SelfKpiSnapshot,
}

/// Full system snapshot for CLI `--json` and future MCP diagnostics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemSnapshot {
    pub sample: SystemTelemetrySample,
    pub logical_cpu_count: usize,
    #[serde(default)]
    pub per_core_cpu_percent: Vec<f32>,
    #[serde(default)]
    pub gpu_engines: Vec<GpuEngineUsage>,
    #[serde(default)]
    pub thread_states: ThreadStateSummary,
    #[serde(default)]
    pub system_uptime_secs: u64,
    pub processes: Vec<ProcessSnapshot>,
    #[serde(default)]
    pub wct_dependency: WctDependencyGraph,
}

pub fn format_protocol(proto: PortProtocol) -> &'static str {
    match proto {
        PortProtocol::Tcp4 => "TCP",
        PortProtocol::Tcp6 => "TCP6",
        PortProtocol::Udp4 => "UDP",
        PortProtocol::Udp6 => "UDP6",
    }
}

pub fn format_tcp_state(state: TcpState) -> &'static str {
    match state {
        TcpState::Closed => "CLOSED",
        TcpState::Listen => "LISTEN",
        TcpState::SynSent => "SYN_SENT",
        TcpState::SynRcvd => "SYN_RCVD",
        TcpState::Established => "ESTABLISHED",
        TcpState::FinWait1 => "FIN_WAIT1",
        TcpState::FinWait2 => "FIN_WAIT2",
        TcpState::CloseWait => "CLOSE_WAIT",
        TcpState::Closing => "CLOSING",
        TcpState::LastAck => "LAST_ACK",
        TcpState::TimeWait => "TIME_WAIT",
        TcpState::DeleteTcb => "DELETE_TCB",
        TcpState::Unknown(_) => "UNKNOWN",
    }
}

pub fn thread_state_name(state: u32) -> &'static str {
    match state {
        0 => "Initialized",
        1 => "Ready",
        2 => "Running",
        3 => "Standby",
        4 => "Terminated",
        5 => "Waiting",
        6 => "Transition",
        7 => "DeferredReady",
        _ => "Unknown",
    }
}

pub fn wait_reason_name(reason: u32) -> &'static str {
    match reason {
        0 => "Executive",
        1 => "FreePage",
        2 => "PageIn",
        3 => "PoolAllocation",
        4 => "DelayExecution",
        5 => "Suspended",
        6 => "UserRequest",
        7 => "WrExecutive",
        8 => "WrFreePage",
        9 => "WrPageIn",
        10 => "WrPoolAllocation",
        11 => "WrDelayExecution",
        12 => "WrSuspended",
        13 => "WrUserRequest",
        14 => "WrEventPair",
        15 => "WrQueue",
        16 => "WrLpcReceive",
        17 => "WrLpcReply",
        18 => "WrVirtualMemory",
        19 => "WrPageOut",
        20 => "WrRendezvous",
        21 => "WrKeyedEvent",
        22 => "WrTerminated",
        23 => "WrProcessInSwap",
        24 => "WrCpuRateControl",
        25 => "WrCalloutStack",
        26 => "WrKernel",
        27 => "WrResource",
        28 => "WrPushLock",
        29 => "WrMutex",
        30 => "WrQuantumEnd",
        31 => "WrDispatchInt",
        32 => "WrPreempted",
        33 => "WrYieldExecution",
        34 => "WrFastMutex",
        35 => "WrGuardedMutex",
        36 => "WrRundown",
        37 => "WrAlertByThreadId",
        38 => "WrDeferredPreempt",
        39 => "WrPhysicalFault",
        _ => "Other",
    }
}
