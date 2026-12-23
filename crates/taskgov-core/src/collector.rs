//! System telemetry collector backed by `taskgov-sys` and a fixed-size `RingBuffer`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use taskgov_sys::{
    enable_debug_privilege, enumerate_handles, enumerate_network_ports, get_foreground_pid,
    query_cpu_topology, query_network_counters, query_object_type_names, query_per_core_times,
    query_process_image_path, query_processes_filtered_threads, query_self_metrics,
    query_system_memory, query_system_times, query_system_uptime_secs, query_thread_wait_chain,
    query_thread_wait_chain_fast, CoreTimesRaw, GpuMonitor, GpuTelemetryRaw, HighResTimer,
    NetworkCountersRaw, OwnedWctSession, SysError, SystemTimesRaw,
};

use crate::conformal::{AdaptiveConformalLatency, ConformalLatencySnapshot};
use crate::inspect_ext::{build_topology_snapshot, summarize_raw_thread_states};
use crate::lavd::{classify_process_lavd, LavdTelemetry};
use crate::model::{
    format_protocol, format_tcp_state, thread_state_name, wait_reason_name, CpuTopologySnapshot,
    GpuEngineUsage, HandleEntry, HandleSummary, HandleTypeCount, PortEntry, ProcessIdentity,
    ProcessSnapshot, SelfKpiSnapshot, SystemSnapshot, SystemTelemetrySample, ThreadSnapshot,
    ThreadStateSummary, WaitChainNode, WaitChainReport,
};
use crate::ring_buffer::RingBuffer;
use crate::wct_graph::{compute_wct_dependency_closure, WctDependencyGraph};

/// Controls which optional telemetry collectors run on a sampling tick.
#[derive(Debug, Clone, Copy)]
pub struct SampleOptions {
    /// Resolve full executable paths via `QueryFullProcessImageNameW` (cached per `ProcessIdentity`).
    pub resolve_image_paths: bool,
    /// Decode per-thread arrays for every process. Disable during `watch`/governor ticks to save CPU & RAM.
    pub include_threads: bool,
    /// Query aggregate NIC RX/TX throughput via `GetIfTable2`.
    pub include_network: bool,
    /// Query GPU utilization and dedicated VRAM via Windows PDH (`pdh.dll`).
    pub include_gpu: bool,
    /// Query Wait Chain Traversal on blocked foreground threads for uPIP priority inheritance.
    pub include_foreground_wct: bool,
    /// Run a 1ms high-resolution OS dispatch-jitter probe to drive the Conformal Latency Governor.
    pub include_dispatch_probe: bool,
    /// Optional explicit foreground PID override (used by headless benchmarks to target a
    /// controlled foreground client process without requiring window focus).
    pub foreground_pid_override: Option<u32>,
    /// Minimum system CPU% required before invoking kernel Wait Chain Traversal (`GetThreadWaitChain`)
    /// on steady-state governor ticks (`0.0` = always run WCT when `include_foreground_wct` is true).
    pub wct_min_system_cpu_percent: f32,
}

impl SampleOptions {
    /// Minimal steady-state sampling preset for `wtm watch` and the 24/7 Resource Governor loop.
    pub const fn lightweight(include_gpu: bool) -> Self {
        Self {
            resolve_image_paths: false,
            include_threads: false,
            include_network: true,
            include_gpu,
            include_foreground_wct: false,
            include_dispatch_probe: false,
            foreground_pid_override: None,
            wct_min_system_cpu_percent: 0.0,
        }
    }

    /// Closed-loop diagnostic preset: lightweight telemetry + live foreground WCT dependency
    /// closure + high-resolution conformal dispatch-jitter sensing (used by MCP & one-shot queries).
    pub const fn governor(include_gpu: bool) -> Self {
        Self::governor_with_restraints(include_gpu, true)
    }

    /// Closed-loop diagnostic preset for interactive display consumers (`wtm watch`, `wtm tui`):
    /// retains `include_network = true` so RX/TX throughput remains live while keeping WCT
    /// restraint-gated (`B07`).
    pub const fn governor_diagnostic(include_gpu: bool, has_active_restraints: bool) -> Self {
        Self {
            resolve_image_paths: false,
            include_threads: false,
            include_network: true,
            include_gpu,
            include_foreground_wct: has_active_restraints,
            include_dispatch_probe: true,
            foreground_pid_override: None,
            wct_min_system_cpu_percent: 0.0,
        }
    }

    /// Closed-loop governor preset that arms fast non-COM WCT strictly when at least one
    /// process is currently restrained (`has_active_restraints == true`). When zero processes
    /// are restrained, ProBalance-induced priority inversion is impossible, so skipping WCT
    /// keeps steady-state CPU near ~0.1% and prevents foreground stall coupling.
    ///
    /// Sets `include_network = false`: `GovernorEngine` does not consume NIC byte counters,
    /// and `GetIfTable2` (`iphlpapi.dll` -> NSI service) blocks for ~65ms unloaded and >1,500ms
    /// under 100% Normal-priority CPU saturation (priority inversion inside the control loop).
    pub const fn governor_with_restraints(include_gpu: bool, has_active_restraints: bool) -> Self {
        Self {
            resolve_image_paths: false,
            include_threads: false,
            include_network: false,
            include_gpu,
            include_foreground_wct: has_active_restraints,
            include_dispatch_probe: true,
            foreground_pid_override: None,
            wct_min_system_cpu_percent: 0.0,
        }
    }

    /// Full diagnostic snapshot preset (includes thread arrays and cached executable paths).
    pub const fn detailed() -> Self {
        Self {
            resolve_image_paths: true,
            include_threads: true,
            include_network: true,
            include_gpu: false,
            include_foreground_wct: true,
            include_dispatch_probe: false,
            foreground_pid_override: None,
            wct_min_system_cpu_percent: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PrevProcessCounters {
    cpu_time_100ns: u64,
    read_bytes: u64,
    write_bytes: u64,
    page_fault_count: u32,
    total_context_switches: u64,
}

/// Stateful, low-overhead Windows telemetry collector.
///
/// Reuses its internal NT query buffer, double-buffers process counter maps, and caches
/// executable paths and kernel object type names to stay well below `< 0.5-1%` CPU and
/// `< 35 MiB` Peak RSS at a 1-second sampling cadence.
pub struct SystemCollector {
    nt_scratch: Vec<u8>,
    logical_cpu_count: usize,
    topology: CpuTopologySnapshot,
    history: RingBuffer<SystemTelemetrySample>,
    prev_sys_times: Option<SystemTimesRaw>,
    prev_core_times: Vec<CoreTimesRaw>,
    prev_net_counters: Option<NetworkCountersRaw>,
    prev_net_tick: Option<Instant>,
    prev_self_cpu_100ns: Option<u64>,
    prev_tick: Option<Instant>,
    prev_sample_filetime_100ns: Option<i64>,
    prev_procs: HashMap<ProcessIdentity, PrevProcessCounters>,
    next_procs_scratch: HashMap<ProcessIdentity, PrevProcessCounters>,
    path_cache: HashMap<ProcessIdentity, Option<String>>,
    object_type_names: Option<HashMap<u16, String>>,
    gpu_monitor: Option<GpuMonitor>,
    gpu_init_attempted: bool,
    wct_session: Option<OwnedWctSession>,
    wct_init_attempted: bool,
    jitter_timer: Option<HighResTimer>,
    jitter_init_attempted: bool,
    conformal_latency: AdaptiveConformalLatency,
    debug_privilege_enabled: bool,
}

impl SystemCollector {
    /// Initializes a new collector with a fixed-size history ring buffer.
    ///
    /// Typical `history_capacity` is `300` (5 minutes of 1-second samples).
    pub fn new(history_capacity: usize) -> Result<Self, SysError> {
        let debug_privilege_enabled = enable_debug_privilege().unwrap_or(false);
        let raw_cores = query_cpu_topology()?;
        let logical_cpu_count = raw_cores.len().max(1);
        let topology = build_topology_snapshot(&raw_cores);

        Ok(Self {
            nt_scratch: Vec::with_capacity(512 * 1024),
            logical_cpu_count,
            topology,
            history: RingBuffer::with_capacity(history_capacity),
            prev_sys_times: None,
            prev_core_times: Vec::with_capacity(logical_cpu_count),
            prev_net_counters: None,
            prev_net_tick: None,
            prev_self_cpu_100ns: None,
            prev_tick: None,
            prev_sample_filetime_100ns: None,
            prev_procs: HashMap::with_capacity(384),
            next_procs_scratch: HashMap::with_capacity(384),
            path_cache: HashMap::with_capacity(384),
            object_type_names: None,
            gpu_monitor: None,
            gpu_init_attempted: false,
            wct_session: OwnedWctSession::open().ok(),
            wct_init_attempted: true,
            jitter_timer: HighResTimer::new().ok(),
            jitter_init_attempted: true,
            conformal_latency: AdaptiveConformalLatency::with_budget_ms(2.0),
            debug_privilege_enabled,
        })
    }

    pub fn set_conformal_budget_ms(&mut self, budget_ms: f64) {
        self.conformal_latency.set_budget_ms(budget_ms);
    }

    pub fn conformal_snapshot(&self) -> ConformalLatencySnapshot {
        self.conformal_latency.snapshot()
    }

    pub fn debug_privilege_enabled(&self) -> bool {
        self.debug_privilege_enabled
    }

    pub fn cpu_topology(&self) -> &CpuTopologySnapshot {
        &self.topology
    }

    pub fn history(&self) -> &RingBuffer<SystemTelemetrySample> {
        &self.history
    }

    /// Convenience wrapper that captures a snapshot with process threads included and GPU polling disabled.
    pub fn sample(&mut self, resolve_image_paths: bool) -> Result<SystemSnapshot, SysError> {
        self.sample_with_options(SampleOptions {
            resolve_image_paths,
            include_threads: true,
            include_network: true,
            include_gpu: false,
            include_foreground_wct: false,
            include_dispatch_probe: false,
            foreground_pid_override: None,
            wct_min_system_cpu_percent: 0.0,
        })
    }

    /// Captures a system snapshot using fine-grained [`SampleOptions`], updates delta CPU/IO/Network/GPU
    /// metrics, and pushes a bounded sample into the telemetry ring buffer.
    pub fn sample_with_options(
        &mut self,
        options: SampleOptions,
    ) -> Result<SystemSnapshot, SysError> {
        let now = Instant::now();
        let timestamp_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let sys_times = query_system_times()?;
        let core_times_now = query_per_core_times(self.logical_cpu_count).unwrap_or_default();
        let per_core_cpu_percent: Vec<f32> =
            if !core_times_now.is_empty() && core_times_now.len() == self.prev_core_times.len() {
                core_times_now
                    .iter()
                    .zip(self.prev_core_times.iter())
                    .map(|(curr, prev)| {
                        let idle = curr.idle_100ns.saturating_sub(prev.idle_100ns);
                        let kern = curr.kernel_100ns.saturating_sub(prev.kernel_100ns);
                        let user = curr.user_100ns.saturating_sub(prev.user_100ns);
                        let total = kern.saturating_add(user);
                        if total > 0 {
                            let busy = total.saturating_sub(idle);
                            ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
                        } else {
                            0.0
                        }
                    })
                    .collect()
            } else {
                vec![0.0; core_times_now.len().max(self.logical_cpu_count)]
            };
        if !core_times_now.is_empty() {
            self.prev_core_times = core_times_now;
        }
        let system_uptime_secs = query_system_uptime_secs();
        let sys_mem = query_system_memory()?;
        let foreground_pid = options.foreground_pid_override.or_else(get_foreground_pid);
        let fg_thread_filter = if options.include_foreground_wct {
            foreground_pid
        } else {
            None
        };
        let raw_procs = query_processes_filtered_threads(
            &mut self.nt_scratch,
            options.include_threads,
            fg_thread_filter,
        )?;

        let elapsed_secs = self
            .prev_tick
            .map(|prev| now.duration_since(prev).as_secs_f64())
            .unwrap_or(0.0);

        // Compute total system CPU% and exact system-wide 100ns CPU capacity delta.
        let (total_cpu_percent, sys_total_delta_100ns) = if let Some(prev) = self.prev_sys_times {
            let idle_delta = sys_times.idle_100ns.saturating_sub(prev.idle_100ns);
            let kernel_delta = sys_times.kernel_100ns.saturating_sub(prev.kernel_100ns);
            let user_delta = sys_times.user_100ns.saturating_sub(prev.user_100ns);
            // Kernel time includes Idle time on Windows.
            let total_delta = kernel_delta.saturating_add(user_delta);
            if total_delta > 0 {
                let busy = total_delta.saturating_sub(idle_delta);
                let pct = ((busy as f64 / total_delta as f64) * 100.0).clamp(0.0, 100.0) as f32;
                (pct, Some(total_delta))
            } else {
                (0.0, None)
            }
        } else {
            (0.0, None)
        };

        // Use GetSystemTimes total delta as the primary CPU% denominator so per-process CPU%
        // stays strictly consistent with system-wide CPU% without wall-clock jitter skew.
        let cpu_denom_100ns = match sys_total_delta_100ns {
            Some(total_delta) if total_delta > 0 => Some(total_delta as f64),
            _ if elapsed_secs > 0.001 => {
                Some(elapsed_secs * 10_000_000.0 * (self.logical_cpu_count as f64))
            }
            _ => None,
        };

        // Aggregate NIC RX/TX throughput using its own dedicated delta timestamp (`prev_net_tick`).
        let (net_rx_bps, net_tx_bps) = if options.include_network {
            match query_network_counters() {
                Ok(curr) => {
                    let net_elapsed = self
                        .prev_net_tick
                        .map(|t| now.duration_since(t).as_secs_f64())
                        .unwrap_or(0.0);
                    let rates = if let Some(prev) = self.prev_net_counters {
                        if net_elapsed > 0.001 {
                            let rx_delta = curr.in_octets.saturating_sub(prev.in_octets);
                            let tx_delta = curr.out_octets.saturating_sub(prev.out_octets);
                            (
                                (rx_delta as f64 / net_elapsed) as u64,
                                (tx_delta as f64 / net_elapsed) as u64,
                            )
                        } else {
                            (0, 0)
                        }
                    } else {
                        (0, 0)
                    };
                    self.prev_net_counters = Some(curr);
                    self.prev_net_tick = Some(now);
                    rates
                }
                Err(_) => (0, 0),
            }
        } else {
            (0, 0)
        };

        // Optional lazy-initialized PDH GPU telemetry (system, per-engine, and per-PID GPU%/VRAM).
        let gpu_raw: Option<GpuTelemetryRaw> = if options.include_gpu {
            if !self.gpu_init_attempted {
                self.gpu_init_attempted = true;
                self.gpu_monitor = GpuMonitor::open().ok();
            }
            self.gpu_monitor
                .as_mut()
                .and_then(|monitor| monitor.sample().ok())
        } else {
            None
        };
        let gpu_percent = gpu_raw.as_ref().map(|g| g.utilization_percent);
        let gpu_dedicated_used_bytes = gpu_raw.as_ref().map(|g| g.dedicated_used_bytes);
        let gpu_shared_used_bytes = gpu_raw.as_ref().map(|g| g.shared_used_bytes);
        let gpu_engines: Vec<GpuEngineUsage> = gpu_raw
            .as_ref()
            .map(|g| {
                g.engine_breakdown
                    .iter()
                    .map(|(name, util)| GpuEngineUsage {
                        name: name.clone(),
                        utilization_percent: *util,
                    })
                    .collect()
            })
            .unwrap_or_default();

        // Optional 1ms high-resolution OS dispatch-jitter probe driving Adaptive Conformal Control.
        let conformal_latency = if options.include_dispatch_probe {
            if !self.jitter_init_attempted {
                self.jitter_init_attempted = true;
                self.jitter_timer = HighResTimer::new().ok();
            }
            if let Some(timer) = self.jitter_timer.as_ref() {
                match timer.sleep_and_measure_jitter_us(1_000) {
                    Ok(jitter_us) => Some(self.conformal_latency.observe_ms(jitter_us / 1_000.0)),
                    Err(_) => Some(self.conformal_latency.snapshot()),
                }
            } else {
                None
            }
        } else {
            None
        };

        // Measure self KPI AFTER any one-time lazy init (e.g., pdh.dll) so steady-state ticks
        // report exact handle stability and true per-tick CPU overhead.
        let self_raw = query_self_metrics()?;
        let self_cpu_percent = match (self.prev_self_cpu_100ns, cpu_denom_100ns) {
            (Some(prev_cpu), Some(denom)) => {
                let delta_100ns = self_raw.cpu_time_100ns.saturating_sub(prev_cpu);
                ((delta_100ns as f64 / denom) * 100.0).clamp(0.0, 100.0) as f32
            }
            _ => 0.0,
        };

        // Reuse double-buffered HashMap to avoid allocating a fresh map on every tick.
        self.next_procs_scratch.clear();
        let mut processes = Vec::with_capacity(raw_procs.len());
        let mut total_threads: usize = 0;
        let mut system_thread_states = ThreadStateSummary::default();
        let mut total_handles: u64 = 0;
        let mut total_io_read_bps: u64 = 0;
        let mut total_io_write_bps: u64 = 0;
        let mut fg_waiting_tids: Vec<u32> = Vec::new();

        for raw in raw_procs {
            let identity = ProcessIdentity {
                pid: raw.pid,
                creation_time_100ns: raw.create_time_100ns,
            };
            let proc_cpu_100ns = raw.kernel_time_100ns.saturating_add(raw.user_time_100ns);

            let (
                cpu_percent,
                delta_cpu_100ns,
                delta_ctx_switches,
                io_read_bps,
                io_write_bps,
                page_fault_rate_per_sec,
            ) = if let Some(prev) = self.prev_procs.get(&identity) {
                let cpu_delta = proc_cpu_100ns.saturating_sub(prev.cpu_time_100ns);
                let cs_delta = raw
                    .total_context_switches
                    .saturating_sub(prev.total_context_switches);
                let cpu_pct = if raw.pid == 0 {
                    0.0
                } else if let Some(denom) = cpu_denom_100ns {
                    ((cpu_delta as f64 / denom) * 100.0).clamp(0.0, 100.0) as f32
                } else {
                    0.0
                };

                let (r_bps, w_bps, pf_rate) = if elapsed_secs > 0.001 {
                    let read_delta = raw.read_bytes.saturating_sub(prev.read_bytes);
                    let write_delta = raw.write_bytes.saturating_sub(prev.write_bytes);
                    // PageFaultCount is a 32-bit kernel counter; use wrapping_sub across rollover.
                    let pf_delta = raw.page_fault_count.wrapping_sub(prev.page_fault_count);
                    (
                        (read_delta as f64 / elapsed_secs) as u64,
                        (write_delta as f64 / elapsed_secs) as u64,
                        pf_delta as f64 / elapsed_secs,
                    )
                } else {
                    (0, 0, 0.0)
                };
                (cpu_pct, cpu_delta, cs_delta, r_bps, w_bps, pf_rate)
            } else if let Some(prev_ft) = self.prev_sample_filetime_100ns {
                // Only attribute accumulated CPU to this tick if the process was genuinely
                // created at/after the previous tick (200ms clock-skew tolerance).
                let born_since_prev_tick =
                    raw.pid != 0 && raw.create_time_100ns >= prev_ft.saturating_sub(2_000_000);
                if born_since_prev_tick {
                    let cpu_pct = if let Some(denom) = cpu_denom_100ns {
                        ((proc_cpu_100ns as f64 / denom) * 100.0).clamp(0.0, 100.0) as f32
                    } else {
                        0.0
                    };
                    let pf_rate = if elapsed_secs > 0.001 {
                        raw.page_fault_count as f64 / elapsed_secs
                    } else {
                        0.0
                    };
                    (
                        cpu_pct,
                        proc_cpu_100ns,
                        raw.total_context_switches,
                        0,
                        0,
                        pf_rate,
                    )
                } else {
                    (0.0, 0, 0, 0, 0, 0.0)
                }
            } else {
                (0.0, 0, 0, 0, 0, 0.0)
            };

            let lavd = if elapsed_secs > 0.001 {
                classify_process_lavd(
                    cpu_percent,
                    delta_cpu_100ns,
                    delta_ctx_switches,
                    elapsed_secs,
                    raw.thread_count,
                    raw.waiting_threads,
                    raw.sync_wait_threads,
                )
            } else {
                LavdTelemetry::default()
            };

            self.next_procs_scratch.insert(
                identity,
                PrevProcessCounters {
                    cpu_time_100ns: proc_cpu_100ns,
                    read_bytes: raw.read_bytes,
                    write_bytes: raw.write_bytes,
                    page_fault_count: raw.page_fault_count,
                    total_context_switches: raw.total_context_switches,
                },
            );

            // Capture blocked foreground thread IDs (bounded to 12) for live WCT uPIP closure.
            if options.include_foreground_wct && foreground_pid == Some(raw.pid) {
                for t in &raw.threads {
                    // Thread state 5 == Waiting in NT kernel. Skip sleeping/IOCP/suspended threads
                    // (`DelayExecution`, `Suspended`, `WrQueue`) which cannot hold a lock wait-chain.
                    let lock_wait_candidate = !matches!(t.wait_reason, 4 | 5 | 11 | 12 | 15);
                    if t.thread_state == 5 && lock_wait_candidate && fg_waiting_tids.len() < 8 {
                        fg_waiting_tids.push(t.tid);
                    }
                }
            }

            let image_path = if options.resolve_image_paths {
                self.path_cache
                    .entry(identity)
                    .or_insert_with(|| query_process_image_path(raw.pid))
                    .clone()
            } else {
                self.path_cache.get(&identity).cloned().flatten()
            };

            total_threads += raw.thread_count as usize;
            total_handles = total_handles.saturating_add(raw.handle_count as u64);
            total_io_read_bps = total_io_read_bps.saturating_add(io_read_bps);
            total_io_write_bps = total_io_write_bps.saturating_add(io_write_bps);

            let threads = if options.include_threads {
                raw.threads
                    .into_iter()
                    .map(|t| ThreadSnapshot {
                        tid: t.tid,
                        priority: t.priority,
                        base_priority: t.base_priority,
                        context_switches: t.context_switches,
                        state: Cow::Borrowed(thread_state_name(t.thread_state)),
                        wait_reason: Cow::Borrowed(wait_reason_name(t.wait_reason)),
                        cpu_time_ms: t.kernel_time_100ns.saturating_add(t.user_time_100ns) / 10_000,
                    })
                    .collect()
            } else {
                Vec::new()
            };

            let proc_thread_states = summarize_raw_thread_states(
                raw.thread_count,
                raw.running_threads,
                raw.ready_threads,
                raw.sync_wait_threads,
                raw.waiting_delay_threads,
                raw.waiting_io_threads,
                raw.suspended_threads,
            );
            system_thread_states.accumulate(proc_thread_states);

            let (proc_gpu_pct, proc_gpu_ded, proc_gpu_shared) = match gpu_raw.as_ref() {
                Some(g) => (
                    g.per_pid_utilization.get(&raw.pid).copied().unwrap_or(0.0),
                    g.per_pid_dedicated_bytes
                        .get(&raw.pid)
                        .copied()
                        .unwrap_or(0),
                    g.per_pid_shared_bytes.get(&raw.pid).copied().unwrap_or(0),
                ),
                None => (0.0, 0, 0),
            };

            processes.push(ProcessSnapshot {
                identity,
                parent_pid: raw.parent_pid,
                name: raw.name,
                image_path,
                session_id: raw.session_id,
                base_priority: raw.base_priority,
                cpu_percent,
                gpu_percent: proc_gpu_pct,
                gpu_dedicated_bytes: proc_gpu_ded,
                gpu_shared_bytes: proc_gpu_shared,
                working_set_bytes: raw.working_set_bytes,
                peak_working_set_bytes: raw.peak_working_set_bytes,
                private_bytes: raw.private_bytes,
                page_fault_count: raw.page_fault_count,
                page_fault_rate_per_sec,
                handle_count: raw.handle_count,
                thread_count: raw.thread_count,
                thread_states: proc_thread_states,
                io_read_bytes_per_sec: io_read_bps,
                io_write_bytes_per_sec: io_write_bps,
                is_foreground: foreground_pid == Some(raw.pid),
                lavd,
                threads,
            });
        }

        // Swap counter maps in-place and prune exited processes from path_cache.
        std::mem::swap(&mut self.prev_procs, &mut self.next_procs_scratch);
        if !self.path_cache.is_empty() {
            let live = &self.prev_procs;
            self.path_cache
                .retain(|identity, _| live.contains_key(identity));
        }
        self.prev_sys_times = Some(sys_times);
        self.prev_self_cpu_100ns = Some(self_raw.cpu_time_100ns);
        self.prev_tick = Some(now);
        const UNIX_TO_FILETIME_100NS: i64 = 116_444_736_000_000_000;
        self.prev_sample_filetime_100ns = Some(
            (timestamp_unix_ms as i64)
                .saturating_mul(10_000)
                .saturating_add(UNIX_TO_FILETIME_100NS),
        );

        // Resolve live foreground Wait-Chain Dependency Graph (reusing one persistent HWCT session).
        // Demand-gated by `wct_min_system_cpu_percent` so idle systems pay zero WCT overhead while
        // elevated-load or active-restraint ticks run full uPIP-WCT priority inheritance.
        let run_wct_now = options.include_foreground_wct
            && !fg_waiting_tids.is_empty()
            && (options.foreground_pid_override.is_some()
                || total_cpu_percent >= options.wct_min_system_cpu_percent);
        let wct_dependency = if run_wct_now {
            if let Some(fg_pid) = foreground_pid {
                if !self.wct_init_attempted {
                    self.wct_init_attempted = true;
                    self.wct_session = OwnedWctSession::open().ok();
                }
                if let Some(session) = self.wct_session.as_ref() {
                    let mut reports = Vec::with_capacity(fg_waiting_tids.len());
                    for tid in fg_waiting_tids {
                        if let Ok(raw) = query_thread_wait_chain_fast(session, tid) {
                            if raw.nodes.len() > 1 {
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
                    }
                    compute_wct_dependency_closure(fg_pid, &reports)
                } else {
                    WctDependencyGraph::default()
                }
            } else {
                WctDependencyGraph::default()
            }
        } else {
            WctDependencyGraph::default()
        };

        let used_phys_bytes = sys_mem
            .total_phys_bytes
            .saturating_sub(sys_mem.avail_phys_bytes);

        let sample = SystemTelemetrySample {
            timestamp_unix_ms,
            total_cpu_percent,
            memory_load_percent: sys_mem.memory_load_percent,
            total_phys_bytes: sys_mem.total_phys_bytes,
            used_phys_bytes,
            total_io_read_bps,
            total_io_write_bps,
            net_rx_bps,
            net_tx_bps,
            gpu_percent,
            gpu_dedicated_used_bytes,
            gpu_shared_used_bytes,
            process_count: processes.len(),
            thread_count: total_threads,
            handle_count: total_handles,
            foreground_pid,
            conformal_latency,
            self_kpi: SelfKpiSnapshot {
                cpu_percent: self_cpu_percent,
                rss_bytes: self_raw.working_set_bytes,
                peak_rss_bytes: self_raw.peak_working_set_bytes,
                private_bytes: self_raw.private_bytes,
                handle_count: self_raw.handle_count,
            },
        };

        self.history.push(sample);

        Ok(SystemSnapshot {
            sample,
            logical_cpu_count: self.logical_cpu_count,
            per_core_cpu_percent,
            gpu_engines,
            thread_states: system_thread_states,
            system_uptime_secs,
            processes,
            wct_dependency,
        })
    }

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
