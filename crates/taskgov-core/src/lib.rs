//! `taskgov-core`: Safe Rust telemetry engine, fixed-size ring buffer, process tree,
//! online Adaptive Conformal Latency tracker, and Wait-Chain Dependency Graph.

#![forbid(unsafe_code)]

pub mod collector;
mod collector_inspect;
pub mod conformal;
pub mod inspect_ext;
pub mod lavd;
pub mod model;
pub mod ring_buffer;
pub mod tree;
pub mod wct_graph;

pub use collector::{SampleOptions, SystemCollector};
pub use conformal::{AdaptiveConformalLatency, ConformalLatencySnapshot};
pub use inspect_ext::{
    control_service, inspect_process_wait_detail, query_cpu_topology_snapshot,
    snapshot_startup_apps, snapshot_windows_services, toggle_startup_app,
};
pub use lavd::{classify_process_lavd, LatencyClass, LavdTelemetry};
pub use model::{
    AppGroupSummary, CoreTierDto, CpuTopologySnapshot, GpuEngineUsage, HandleEntry, HandleSummary,
    HandleTypeCount, LogicalCoreDto, PartitionModeDto, PortEntry, ProcessIdentity, ProcessSnapshot,
    ProcessWaitDetail, SelfKpiSnapshot, StartupAppEntry, SystemSnapshot, SystemTelemetrySample,
    ThreadSnapshot, ThreadStateSummary, TopologyPartitionDto, WaitChainNode, WaitChainReport,
    WindowsServiceEntry,
};
pub use ring_buffer::RingBuffer;
pub use tree::{build_app_groups, build_process_tree, ProcessTreeNode};
pub use wct_graph::{compute_wct_dependency_closure, WctBlockingEdge, WctDependencyGraph};
