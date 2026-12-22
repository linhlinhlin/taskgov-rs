//! Live Wait-Chain Dependency Graph (`WctDependencyGraph`) for Userspace Priority Inheritance
//! (`uPIP-WCT`) and Deadlock Isolation.
//!
//! Converts raw Windows Wait Chain Traversal (`GetThreadWaitChain`) reports for the foreground
//! process into a verified set of transitive acyclic blocker PIDs (exempted & immediately restored
//! to prevent priority inversion) while strictly separating cyclic deadlocks so the governor
//! never boosts a deadlock spin cycle.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::model::WaitChainReport;

/// Auditable cross-process blocking edge discovered via Windows Wait Chain Traversal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WctBlockingEdge {
    pub blocked_pid: u32,
    pub blocked_tid: u32,
    pub blocker_pid: u32,
    pub blocker_tid: Option<u32>,
    pub lock_kind: String,
    pub is_deadlock_cycle: bool,
}

/// Transitive dependency closure rooted at the foreground process.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WctDependencyGraph {
    pub foreground_pid: Option<u32>,
    /// Distinct background PIDs transitively blocking the foreground process without a cycle.
    /// These PIDs MUST be exempted from restraint and immediately restored (uPIP-WCT).
    pub acyclic_blocker_pids: Vec<u32>,
    /// Distinct PIDs participating in a confirmed Windows deadlock cycle (excluded from boost!).
    pub deadlock_cycle_pids: Vec<u32>,
    /// Concrete wait-chain edges for CLI/TUI/MCP diagnostics.
    pub edges: Vec<WctBlockingEdge>,
}

impl WctDependencyGraph {
    pub fn is_empty(&self) -> bool {
        self.acyclic_blocker_pids.is_empty() && self.deadlock_cycle_pids.is_empty()
    }
}

/// Computes the deterministic transitive blocking closure from WCT reports of `foreground_pid`.
///
/// A Windows WCT chain alternates `[Thread_0 (FG), Lock_1, Thread_1 (Blocker_1), Lock_2, Thread_2, ...]`.
/// - If `report.is_deadlock_cycle == false`, every distinct non-zero `Thread_k.process_id != fg_pid`
///   is added to `acyclic_blocker_pids` (unless also observed in a deadlock cycle).
/// - If `report.is_deadlock_cycle == true`, all participating PIDs are placed in
///   `deadlock_cycle_pids` and removed from `acyclic_blocker_pids`.
pub fn compute_wct_dependency_closure(
    foreground_pid: u32,
    reports: &[WaitChainReport],
) -> WctDependencyGraph {
    let mut acyclic_set: BTreeSet<u32> = BTreeSet::new();
    let mut deadlock_set: BTreeSet<u32> = BTreeSet::new();
    let mut edges: Vec<WctBlockingEdge> = Vec::new();

    for report in reports {
        if report.nodes.len() < 2 {
            continue;
        }

        // When Windows reports `is_deadlock_cycle == true`, a cycle may be a downstream subset
        // (e.g. `FG -> A -> B -> C -> B`). Locate the first repeated `(pid, tid)` thread node
        // so only actual cycle participants are placed in `deadlock_set`, while upstream
        // non-cyclic waiters (`A`) are not misclassified as deadlocked.
        let cycle_start_idx: Option<usize> = if report.is_deadlock_cycle {
            let mut seen: Vec<(usize, u32, Option<u32>)> = Vec::new();
            let mut found = None;
            for (idx, n) in report.nodes.iter().enumerate() {
                if n.object_type == "Thread" {
                    if let Some(pid) = n.process_id {
                        if let Some((first_idx, _, _)) =
                            seen.iter().find(|&&(_, p, t)| p == pid && t == n.thread_id)
                        {
                            found = Some(*first_idx);
                            break;
                        }
                        seen.push((idx, pid, n.thread_id));
                    }
                }
            }
            // If Windows truncated the repeated terminal node, conservatively start at index 1.
            Some(found.unwrap_or(1))
        } else {
            None
        };

        let mut prev_pid = foreground_pid;
        let mut prev_tid = report.thread_id;
        let mut pending_lock = String::from("Wait");

        for (idx, node) in report.nodes.iter().enumerate().skip(1) {
            if node.object_type == "Thread" {
                if let Some(target_pid) = node.process_id {
                    let node_in_cycle = cycle_start_idx.map(|s| idx >= s).unwrap_or(false);
                    if target_pid != 0 && target_pid != prev_pid {
                        edges.push(WctBlockingEdge {
                            blocked_pid: prev_pid,
                            blocked_tid: prev_tid,
                            blocker_pid: target_pid,
                            blocker_tid: node.thread_id,
                            lock_kind: pending_lock.clone(),
                            is_deadlock_cycle: node_in_cycle,
                        });
                    }
                    if target_pid != 0 && target_pid != foreground_pid {
                        if node_in_cycle {
                            deadlock_set.insert(target_pid);
                        } else if !report.is_deadlock_cycle {
                            acyclic_set.insert(target_pid);
                        }
                    }
                    if target_pid != 0 {
                        prev_pid = target_pid;
                    }
                    if let Some(tid) = node.thread_id {
                        prev_tid = tid;
                    }
                    pending_lock = String::from("Wait");
                }
            } else {
                pending_lock = if let Some(ref name) = node.lock_name {
                    format!("{}({})", node.object_type, name)
                } else {
                    node.object_type.clone()
                };
            }
        }
    }

    // Never grant uPIP priority inheritance to a PID confirmed inside a deadlock cycle.
    for dead_pid in &deadlock_set {
        acyclic_set.remove(dead_pid);
    }

    WctDependencyGraph {
        foreground_pid: Some(foreground_pid),
        acyclic_blocker_pids: acyclic_set.into_iter().collect(),
        deadlock_cycle_pids: deadlock_set.into_iter().collect(),
        edges,
    }
}

#[cfg(test)]
mod tests {
    use super::compute_wct_dependency_closure;
    use crate::model::{WaitChainNode, WaitChainReport};

    fn thread_node(pid: u32, tid: u32, status: &str) -> WaitChainNode {
        WaitChainNode {
            object_type: "Thread".into(),
            object_status: status.into(),
            process_id: Some(pid),
            thread_id: Some(tid),
            wait_time: Some(50),
            context_switches: Some(10),
            lock_name: None,
        }
    }

    fn lock_node(kind: &str, name: Option<&str>) -> WaitChainNode {
        WaitChainNode {
            object_type: kind.into(),
            object_status: "Owned".into(),
            process_id: None,
            thread_id: None,
            wait_time: None,
            context_switches: None,
            lock_name: name.map(str::to_string),
        }
    }

    #[test]
    fn extracts_multi_hop_acyclic_blockers_for_upip() {
        // FG(100) -> Mutex -> Helper(200) -> ALPC -> Worker(300)
        let rep = WaitChainReport {
            thread_id: 1001,
            is_deadlock_cycle: false,
            nodes: vec![
                thread_node(100, 1001, "Blocked"),
                lock_node("Mutex", Some("Local\\IPC")),
                thread_node(200, 2001, "Blocked"),
                lock_node("Alpc", None),
                thread_node(300, 3001, "Running"),
            ],
        };
        let g = compute_wct_dependency_closure(100, &[rep]);
        assert_eq!(g.acyclic_blocker_pids, vec![200, 300]);
        assert!(g.deadlock_cycle_pids.is_empty());
        assert_eq!(g.edges.len(), 2);
        assert_eq!(g.edges[0].blocker_pid, 200);
        assert_eq!(g.edges[1].blocker_pid, 300);
    }

    #[test]
    fn isolates_deadlock_cycles_and_never_promotes_them() {
        let rep = WaitChainReport {
            thread_id: 1001,
            is_deadlock_cycle: true,
            nodes: vec![
                thread_node(100, 1001, "Blocked"),
                lock_node("Mutex", Some("M1")),
                thread_node(400, 4001, "Blocked"),
                lock_node("Mutex", Some("M2")),
                thread_node(100, 1001, "Blocked"),
            ],
        };
        let g = compute_wct_dependency_closure(100, &[rep]);
        assert!(g.acyclic_blocker_pids.is_empty());
        assert_eq!(g.deadlock_cycle_pids, vec![400]);
    }

    #[test]
    fn isolates_only_downstream_cycle_participants_not_upstream_waiters() {
        // FG(100) -> A(200) -> B(300) -> C(400) -> B(300): only B and C are in the cycle.
        let rep = WaitChainReport {
            thread_id: 1001,
            is_deadlock_cycle: true,
            nodes: vec![
                thread_node(100, 1001, "Blocked"),
                lock_node("Mutex", Some("L1")),
                thread_node(200, 2001, "Blocked"),
                lock_node("Mutex", Some("L2")),
                thread_node(300, 3001, "Blocked"),
                lock_node("Mutex", Some("L3")),
                thread_node(400, 4001, "Blocked"),
                lock_node("Mutex", Some("L2")),
                thread_node(300, 3001, "Blocked"),
            ],
        };
        let g = compute_wct_dependency_closure(100, &[rep]);
        assert!(g.acyclic_blocker_pids.is_empty());
        assert_eq!(g.deadlock_cycle_pids, vec![300, 400]);
        assert!(!g.deadlock_cycle_pids.contains(&200));
    }
}
