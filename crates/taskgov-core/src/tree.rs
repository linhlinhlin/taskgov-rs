//! Parent-child process tree reconstruction (PID-reuse safe) and app-group aggregation.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::model::{AppGroupSummary, ProcessSnapshot};

/// Node in the reconstructed Windows process hierarchy, including aggregated subtree totals.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessTreeNode {
    pub pid: u32,
    pub parent_pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub working_set_bytes: u64,
    pub handle_count: u32,
    pub thread_count: u32,
    pub is_foreground: bool,
    pub subtree_cpu_percent: f32,
    pub subtree_working_set_bytes: u64,
    pub subtree_process_count: usize,
    pub subtree_has_foreground: bool,
    pub children: Vec<ProcessTreeNode>,
}

/// Builds a forest of parent-child process trees from a flat process snapshot.
///
/// Validates that a putative parent was created **no later than** its child
/// (`parent.creation_time_100ns <= child.creation_time_100ns`) and is not the same PID,
/// preventing false cycles caused by Windows PID reuse.
pub fn build_process_tree(processes: &[ProcessSnapshot]) -> Vec<ProcessTreeNode> {
    let mut by_pid: HashMap<u32, usize> = HashMap::with_capacity(processes.len());
    for (idx, proc) in processes.iter().enumerate() {
        by_pid.insert(proc.identity.pid, idx);
    }

    let mut children_map: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut roots: Vec<usize> = Vec::new();

    for (idx, proc) in processes.iter().enumerate() {
        let pid = proc.identity.pid;
        let ppid = proc.parent_pid;

        let valid_parent = if pid == 0 || ppid == pid {
            false
        } else if let Some(&parent_idx) = by_pid.get(&ppid) {
            let parent = &processes[parent_idx];
            // Idle/System (pid 0/4) may report 0 creation_time; otherwise verify chronological order.
            parent.identity.creation_time_100ns == 0
                || proc.identity.creation_time_100ns == 0
                || parent.identity.creation_time_100ns <= proc.identity.creation_time_100ns
        } else {
            false
        };

        if valid_parent {
            children_map.entry(ppid).or_default().push(idx);
        } else {
            roots.push(idx);
        }
    }

    fn build_node(
        idx: usize,
        processes: &[ProcessSnapshot],
        children_map: &HashMap<u32, Vec<usize>>,
        visited: &mut [bool],
    ) -> ProcessTreeNode {
        visited[idx] = true;
        let p = &processes[idx];
        let mut child_nodes = Vec::new();
        if let Some(child_indices) = children_map.get(&p.identity.pid) {
            for &c_idx in child_indices {
                if !visited[c_idx] {
                    child_nodes.push(build_node(c_idx, processes, children_map, visited));
                }
            }
        }
        child_nodes.sort_by(|a, b| {
            b.subtree_cpu_percent
                .total_cmp(&a.subtree_cpu_percent)
                .then_with(|| {
                    b.subtree_working_set_bytes
                        .cmp(&a.subtree_working_set_bytes)
                })
        });

        let mut subtree_cpu_percent = p.cpu_percent;
        let mut subtree_working_set_bytes = p.working_set_bytes;
        let mut subtree_process_count: usize = 1;
        let mut subtree_has_foreground = p.is_foreground;

        for child in &child_nodes {
            subtree_cpu_percent += child.subtree_cpu_percent;
            subtree_working_set_bytes =
                subtree_working_set_bytes.saturating_add(child.subtree_working_set_bytes);
            subtree_process_count += child.subtree_process_count;
            subtree_has_foreground |= child.subtree_has_foreground;
        }

        ProcessTreeNode {
            pid: p.identity.pid,
            parent_pid: p.parent_pid,
            name: p.name.clone(),
            cpu_percent: p.cpu_percent,
            working_set_bytes: p.working_set_bytes,
            handle_count: p.handle_count,
            thread_count: p.thread_count,
            is_foreground: p.is_foreground,
            subtree_cpu_percent,
            subtree_working_set_bytes,
            subtree_process_count,
            subtree_has_foreground,
            children: child_nodes,
        }
    }

    let mut visited = vec![false; processes.len()];
    let mut forest = Vec::with_capacity(roots.len());
    for root_idx in roots {
        if !visited[root_idx] {
            forest.push(build_node(root_idx, processes, &children_map, &mut visited));
        }
    }

    // Safety net: if any cycle remained among processes with identical 0 timestamps, attach as root.
    for idx in 0..processes.len() {
        if !visited[idx] {
            forest.push(build_node(idx, processes, &children_map, &mut visited));
        }
    }

    forest.sort_by(|a, b| {
        b.subtree_cpu_percent
            .total_cmp(&a.subtree_cpu_percent)
            .then_with(|| {
                b.subtree_working_set_bytes
                    .cmp(&a.subtree_working_set_bytes)
            })
    });
    forest
}

/// Groups processes by normalized executable name (case-insensitive on Windows).
pub fn build_app_groups(processes: &[ProcessSnapshot]) -> Vec<AppGroupSummary> {
    let mut groups: HashMap<String, AppGroupSummary> = HashMap::new();

    for p in processes {
        let key = p.name.to_ascii_lowercase();
        let entry = groups.entry(key).or_insert_with(|| AppGroupSummary {
            name: p.name.clone(),
            process_count: 0,
            pids: Vec::new(),
            total_cpu_percent: 0.0,
            total_working_set_bytes: 0,
            total_private_bytes: 0,
            total_handles: 0,
            total_threads: 0,
            has_foreground: false,
        });

        entry.process_count += 1;
        entry.pids.push(p.identity.pid);
        entry.total_cpu_percent += p.cpu_percent;
        entry.total_working_set_bytes = entry
            .total_working_set_bytes
            .saturating_add(p.working_set_bytes);
        entry.total_private_bytes = entry.total_private_bytes.saturating_add(p.private_bytes);
        entry.total_handles = entry.total_handles.saturating_add(p.handle_count);
        entry.total_threads = entry.total_threads.saturating_add(p.thread_count);
        entry.has_foreground |= p.is_foreground;
    }

    let mut list: Vec<AppGroupSummary> = groups.into_values().collect();
    list.sort_by(|a, b| {
        b.total_cpu_percent
            .total_cmp(&a.total_cpu_percent)
            .then_with(|| b.total_working_set_bytes.cmp(&a.total_working_set_bytes))
    });
    list
}

#[cfg(test)]
mod tests {
    use super::{build_app_groups, build_process_tree};
    use crate::model::{ProcessIdentity, ProcessSnapshot};

    fn fake_proc(pid: u32, ppid: u32, created: i64, name: &str, cpu: f32) -> ProcessSnapshot {
        ProcessSnapshot {
            identity: ProcessIdentity {
                pid,
                creation_time_100ns: created,
            },
            parent_pid: ppid,
            name: name.to_string(),
            image_path: None,
            session_id: 1,
            base_priority: 8,
            cpu_percent: cpu,
            gpu_percent: 0.0,
            gpu_dedicated_bytes: 0,
            gpu_shared_bytes: 0,
            working_set_bytes: 1024 * 1024,
            peak_working_set_bytes: 2 * 1024 * 1024,
            private_bytes: 512 * 1024,
            page_fault_count: 0,
            page_fault_rate_per_sec: 0.0,
            handle_count: 10,
            thread_count: 2,
            thread_states: crate::model::ThreadStateSummary::default(),
            io_read_bytes_per_sec: 0,
            io_write_bytes_per_sec: 0,
            is_foreground: false,
            lavd: crate::LavdTelemetry::default(),
            threads: Vec::new(),
        }
    }

    #[test]
    fn rejects_recycled_pid_parent_created_after_child() {
        // PID 100 was created AFTER PID 200 (meaning original PID 100 exited and was recycled).
        let procs = vec![
            fake_proc(100, 4, 5000, "recycled.exe", 1.0),
            fake_proc(200, 100, 1000, "older_child.exe", 2.0),
            fake_proc(300, 200, 2000, "real_grandchild.exe", 3.0),
        ];

        let tree = build_process_tree(&procs);
        // Both 200 and 100 should be top-level roots; 300 must be a child of 200.
        assert_eq!(tree.len(), 2);
        let node_200 = tree.iter().find(|n| n.pid == 200).expect("pid 200 root");
        assert_eq!(node_200.children.len(), 1);
        assert_eq!(node_200.children[0].pid, 300);
    }

    #[test]
    fn groups_multi_process_apps_case_insensitively() {
        let procs = vec![
            fake_proc(10, 4, 100, "Chrome.exe", 12.5),
            fake_proc(11, 10, 200, "chrome.exe", 7.5),
            fake_proc(20, 4, 300, "rustc.exe", 45.0),
        ];

        let groups = build_app_groups(&procs);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name, "rustc.exe");
        assert_eq!(groups[1].process_count, 2);
        assert!((groups[1].total_cpu_percent - 20.0).abs() < 0.01);
    }

    #[test]
    fn sorts_process_tree_roots_by_subtree_cpu_and_memory() {
        // Idle shell root (0.1% CPU) spawns a heavy compiler child (65.0% CPU).
        // Another standalone process uses 10.0% CPU.
        // The shell root must rank #1 because its subtree CPU is 65.1% > 10.0%.
        let procs = vec![
            fake_proc(10, 4, 100, "standalone.exe", 10.0),
            fake_proc(20, 4, 100, "powershell.exe", 0.1),
            fake_proc(21, 20, 200, "cargo.exe", 2.0),
            fake_proc(22, 21, 300, "rustc.exe", 63.0),
        ];

        let forest = build_process_tree(&procs);
        assert_eq!(forest.len(), 2);
        assert_eq!(forest[0].name, "powershell.exe");
        assert_eq!(forest[0].subtree_process_count, 3);
        assert!((forest[0].subtree_cpu_percent - 65.1).abs() < 0.01);
        assert_eq!(forest[0].subtree_working_set_bytes, 3 * 1024 * 1024);
        assert_eq!(forest[1].name, "standalone.exe");
    }
}
