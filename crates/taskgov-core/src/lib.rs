//! `taskgov-core`: 100% safe Rust domain layer for TaskGov-RS.
//!
//! All Win32/NT `unsafe` interactions are strictly isolated inside `taskgov-sys`.

#![forbid(unsafe_code)]

pub mod collector;
pub mod model;
pub mod ring_buffer;
pub mod tree;

pub use collector::{SampleOptions, SystemCollector};
pub use model::{
    AppGroupSummary, CoreTierDto, CpuTopologySnapshot, HandleEntry, HandleSummary, HandleTypeCount,
    LogicalCoreDto, PortEntry, ProcessIdentity, ProcessSnapshot, SelfKpiSnapshot, SystemSnapshot,
    SystemTelemetrySample, ThreadSnapshot, WaitChainNode, WaitChainReport,
};
pub use ring_buffer::RingBuffer;
pub use tree::{build_app_groups, build_process_tree, ProcessTreeNode};
