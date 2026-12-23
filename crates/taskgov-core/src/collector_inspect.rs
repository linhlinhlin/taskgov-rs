//! On-demand kernel handle, Wait-Chain, and TCP/UDP port inspection methods on [`SystemCollector`].

use std::collections::HashMap;

use taskgov_sys::{
    enumerate_handles, enumerate_network_ports, query_object_type_names, query_thread_wait_chain,
    OwnedWctSession, SysError,
};

use crate::collector::SystemCollector;
use crate::model::{
    format_protocol, format_tcp_state, HandleEntry, HandleSummary, HandleTypeCount, PortEntry,
    ProcessSnapshot, ThreadSnapshot, WaitChainNode, WaitChainReport,
};

impl SystemCollector {
    /// Enumerates and summarizes open kernel handles for a specific PID, resolving kernel
    /// `object_type_index` values to human-readable type names (`File`, `Event`, `Mutant`, ...).
    pub fn inspect_process_handles(
        &mut self,
        pid: u32,
        max_sample_entries: usize,
    ) -> Result<HandleSummary, SysError> {
        let raw = enumerate_handles(Some(pid))?;
        let total_handles = raw.len();

        if self.object_type_names.is_none() {
            self.object_type_names = Some(query_object_type_names().unwrap_or_default());
        }
        let type_names = self.object_type_names.as_ref();

        let mut counts: HashMap<u16, usize> = HashMap::new();
        for h in &raw {
            *counts.entry(h.object_type_index).or_insert(0) += 1;
        }
        let mut by_type: Vec<HandleTypeCount> = counts
            .into_iter()
            .map(|(type_index, count)| {
                let type_name = type_names
                    .and_then(|m| m.get(&type_index))
                    .cloned()
                    .unwrap_or_else(|| format!("Type#{type_index}"));
                HandleTypeCount {
                    type_index,
                    type_name,
                    count,
                }
            })
            .collect();
        by_type.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.type_name.cmp(&b.type_name))
        });

        let sample_entries = raw
            .into_iter()
            .take(max_sample_entries)
            .map(|h| HandleEntry {
                handle_value: h.handle_value,
                object_type_index: h.object_type_index,
                granted_access: h.granted_access,
                handle_attributes: h.handle_attributes,
            })
            .collect();

        Ok(HandleSummary {
            pid,
            total_handles,
            by_type,
            sample_entries,
        })
    }

    /// Runs Wait Chain Traversal (WCT) across threads of a process and sorts the most
    /// diagnostically relevant chains first (deadlocks -> multi-hop blocks -> blocked -> running).
    pub fn inspect_wait_chains(
        &self,
        threads: &[ThreadSnapshot],
        max_threads: usize,
    ) -> Result<Vec<WaitChainReport>, SysError> {
        let session = OwnedWctSession::open()?;
        let mut reports = Vec::new();

        for t in threads.iter().take(max_threads) {
            if let Ok(raw) = query_thread_wait_chain(&session, t.tid) {
                reports.push(WaitChainReport {
                    thread_id: raw.thread_id,
                    is_deadlock_cycle: raw.is_deadlock_cycle,
                    nodes: raw
                        .nodes
                        .into_iter()
                        .map(|n| WaitChainNode {
                            object_type: n.object_type.to_string(),
                            object_status: n.object_status.to_string(),
                            process_id: n.process_id,
                            thread_id: n.thread_id,
                            wait_time: n.wait_time,
                            context_switches: n.context_switches,
                            lock_name: n.lock_name,
                        })
                        .collect(),
                });
            }
        }

        reports.sort_by(|a, b| {
            let a_blocked = a
                .nodes
                .first()
                .map(|n| n.object_status == "Blocked")
                .unwrap_or(false);
            let b_blocked = b
                .nodes
                .first()
                .map(|n| n.object_status == "Blocked")
                .unwrap_or(false);
            b.is_deadlock_cycle
                .cmp(&a.is_deadlock_cycle)
                .then_with(|| b.nodes.len().cmp(&a.nodes.len()))
                .then_with(|| b_blocked.cmp(&a_blocked))
                .then_with(|| a.thread_id.cmp(&b.thread_id))
        });

        Ok(reports)
    }

    /// Enumerates TCP/UDP endpoints enriched with process names from a snapshot.
    pub fn snapshot_ports(
        &self,
        processes: &[ProcessSnapshot],
    ) -> Result<Vec<PortEntry>, SysError> {
        let pid_names: HashMap<u32, &str> = processes
            .iter()
            .map(|p| (p.identity.pid, p.name.as_str()))
            .collect();

        let raw = enumerate_network_ports()?;
        let mut ports: Vec<PortEntry> = raw
            .into_iter()
            .map(|r| PortEntry {
                protocol: format_protocol(r.protocol).to_string(),
                local_addr: r.local_addr.to_string(),
                local_port: r.local_port,
                remote_addr: r.remote_addr.map(|ip| ip.to_string()),
                remote_port: r.remote_port,
                state: r.tcp_state.map(|s| format_tcp_state(s).to_string()),
                pid: r.pid,
                process_name: pid_names
                    .get(&r.pid)
                    .copied()
                    .unwrap_or("<unknown>")
                    .to_string(),
            })
            .collect();

        ports.sort_by(|a, b| {
            a.local_port
                .cmp(&b.local_port)
                .then_with(|| a.protocol.cmp(&b.protocol))
        });
        Ok(ports)
    }
}
