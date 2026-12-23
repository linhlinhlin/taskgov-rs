//! `taskgov-core`: Safe Rust telemetry engine, fixed-size ring buffer, process tree,
//! online Adaptive Conformal Latency tracker, and Wait-Chain Dependency Graph.

#![forbid(unsafe_code)]

pub mod collector;
pub mod conformal;
pub mod lavd;
pub mod model;
pub mod ring_buffer;
pub mod tree;
pub mod wct_graph;

pub use collector::{SampleOptions, SystemCollector};
pub use conformal::{AdaptiveConformalLatency, ConformalLatencySnapshot};
pub use lavd::{classify_process_lavd, LatencyClass, LavdTelemetry};
pub use model::{
    AppGroupSummary, CoreTierDto, CpuTopologySnapshot, HandleEntry, HandleSummary, HandleTypeCount,
    LogicalCoreDto, PartitionModeDto, PortEntry, ProcessIdentity, ProcessSnapshot, SelfKpiSnapshot,
    SystemSnapshot, SystemTelemetrySample, ThreadSnapshot, TopologyPartitionDto, WaitChainNode,
    WaitChainReport,
};
pub use ring_buffer::RingBuffer;
pub use tree::{build_app_groups, build_process_tree, ProcessTreeNode};
pub use wct_graph::{compute_wct_dependency_closure, WctBlockingEdge, WctDependencyGraph};
