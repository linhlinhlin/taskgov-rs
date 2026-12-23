//! Ultra-lightweight native Win32 Desktop GUI (`wtm gui`) — `#![forbid(unsafe_code)]`.
//!
//! Connects as a thin client to a running `wtm service` over local Named Pipe IPC (or runs
//! standalone if no service is active) and renders a matte-obsidian dot-matrix Bento dashboard
//! covering all 5 telemetry dimensions (`CPU`, `RAM`, `GPU`, `Disk I/O`, `Network`), Conformal
//! latency gating, live sortable processes, and decision audit timeline via `taskgov_sys::NativeWindow`
//! double-buffered GDI (~6-11 MiB RSS, 0 GDI handle leaks).

mod dotmatrix;
mod draw;
mod panels;
mod theme;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use taskgov_core::{
    CpuTopologySnapshot, SampleOptions, SystemCollector, SystemSnapshot, SystemTelemetrySample,
};
use taskgov_policy::{GovernorConfig, GovernorDecision, GovernorRuntime};
use taskgov_sys::{current_gdi_object_count, query_self_metrics, GuiEvent, NativeWindow};

use self::theme::{GuiSort, HitRect, HitTarget};
use crate::format::unix_now_ms;
use crate::service_ipc::{
    fetch_tui_state, probe_service_pipe, request_restore_all, request_set_dry_run,
};

/// Startup options for `wtm gui`.
#[derive(Debug, Clone)]
pub struct GuiOptions {
    pub config: Option<PathBuf>,
    pub enforce: bool,
    pub interval_ms: u64,
    pub no_gpu: bool,
    pub pipe: String,
    pub standalone: bool,
    pub headless_ticks: usize,
    pub screenshot: Option<PathBuf>,
}

pub(super) enum GuiBackend {
    ServiceClient {
        pipe: String,
        topology: CpuTopologySnapshot,
        dry_run: bool,
        history: Vec<SystemTelemetrySample>,
        decisions: Vec<GovernorDecision>,
        connected: bool,
    },
    Standalone {
        collector: Box<SystemCollector>,
        runtime: Box<GovernorRuntime>,
        sample_opts: SampleOptions,
    },
}

pub(super) struct GuiApp {
    backend: GuiBackend,
    snapshot: SystemSnapshot,
    active_restraints: usize,
    enforced_restraints: usize,
    ui_rss_bytes: u64,
    ui_handles: u32,
    ui_gdi_objects: u32,
    sort_by: GuiSort,
    proc_scroll: usize,
    selected_row: usize,
    paused: bool,
    toast: String,
}

impl GuiApp {
    fn new(opts: &GuiOptions) -> Result<Self, Box<dyn std::error::Error>> {
        let self_m = query_self_metrics().ok();
        let ui_rss_bytes = self_m.map(|m| m.working_set_bytes).unwrap_or(0);
        let ui_handles = self_m.map(|m| m.handle_count).unwrap_or(0);
        let ui_gdi_objects = current_gdi_object_count();

        if !opts.standalone && opts.config.is_none() && probe_service_pipe(&opts.pipe) {
            if let Ok(mut st) = fetch_tui_state(&opts.pipe) {
                if opts.enforce && st.dry_run && request_set_dry_run(&opts.pipe, false).is_ok() {
                    st.dry_run = false;
                }
                return Ok(Self {
                    backend: GuiBackend::ServiceClient {
                        pipe: opts.pipe.clone(),
                        topology: st.topology,
                        dry_run: st.dry_run,
                        history: st.history,
                        decisions: st.decisions,
                        connected: true,
                    },
                    snapshot: st.snapshot,
                    active_restraints: st.active_restraints,
                    enforced_restraints: st.enforced_restraints,
                    ui_rss_bytes,
                    ui_handles,
                    ui_gdi_objects,
                    sort_by: GuiSort::Cpu,
                    proc_scroll: 0,
                    selected_row: 0,
                    paused: false,
                    toast: format!("Connected to Service IPC `{}`", opts.pipe),
                });
            }
        }

        let mut cfg = match &opts.config {
            Some(p) => GovernorConfig::load_from_file(p)?,
            None => GovernorConfig::default_recommended(),
        };
        if opts.enforce {
            cfg.dry_run = false;
        }
        let mut collector = SystemCollector::new(120)?;
        collector.set_conformal_budget_ms(cfg.probalance.latency_budget_ms);
        let topo = collector.cpu_topology().clone();
        let runtime = GovernorRuntime::new(cfg, &topo, 128);
        let sample_opts = SampleOptions::governor_diagnostic(!opts.no_gpu, false);
        let _ = collector.sample_with_options(sample_opts)?;
        std::thread::sleep(Duration::from_millis(120));
        let snapshot = collector.sample_with_options(sample_opts)?;

        Ok(Self {
            backend: GuiBackend::Standalone {
                collector: Box::new(collector),
                runtime: Box::new(runtime),
                sample_opts,
            },
            snapshot,
            active_restraints: 0,
            enforced_restraints: 0,
            ui_rss_bytes,
            ui_handles,
            ui_gdi_objects,
            sort_by: GuiSort::Cpu,
            proc_scroll: 0,
            selected_row: 0,
            paused: false,
            toast:
                "Standalone mode — click controls or press [E] Mode / [X] Restore / [Space] Pause"
                    .into(),
        })
    }

    pub(super) fn is_service_client(&self) -> bool {
        matches!(self.backend, GuiBackend::ServiceClient { .. })
    }

    pub(super) fn is_dry_run(&self) -> bool {
        match &self.backend {
            GuiBackend::ServiceClient { dry_run, .. } => *dry_run,
            GuiBackend::Standalone { runtime, .. } => runtime.config().dry_run,
        }
    }

    pub(super) fn history(&self) -> Vec<SystemTelemetrySample> {
        match &self.backend {
            GuiBackend::ServiceClient { history, .. } => history.clone(),
            GuiBackend::Standalone { collector, .. } => {
                collector.history().iter().copied().collect()
            }
        }
    }

    pub(super) fn decisions(&self) -> Vec<GovernorDecision> {
        match &self.backend {
            GuiBackend::ServiceClient { decisions, .. } => decisions.clone(),
            GuiBackend::Standalone { runtime, .. } => {
                let mut v: Vec<GovernorDecision> = runtime.decision_log().iter().cloned().collect();
                v.reverse();
                v
            }
        }
    }

    fn refresh(&mut self) {
        if let Ok(m) = query_self_metrics() {
            self.ui_rss_bytes = m.working_set_bytes;
            self.ui_handles = m.handle_count;
        }
        self.ui_gdi_objects = current_gdi_object_count();

        match &mut self.backend {
            GuiBackend::ServiceClient {
                pipe,
                topology,
                dry_run,
                history,
                decisions,
                connected,
            } => match fetch_tui_state(pipe) {
                Ok(st) => {
                    *topology = st.topology;
                    *dry_run = st.dry_run;
                    *history = st.history;
                    *decisions = st.decisions;
                    *connected = true;
                    self.active_restraints = st.active_restraints;
                    self.enforced_restraints = st.enforced_restraints;
                    self.snapshot = st.snapshot;
                }
                Err(err) => {
                    *connected = false;
                    self.toast = format!("Service IPC unreachable: {err}");
                }
            },
            GuiBackend::Standalone {
                collector,
                runtime,
                sample_opts,
            } => {
                let opts = SampleOptions::governor_diagnostic(
                    sample_opts.include_gpu,
                    runtime.has_any_active_governance(),
                );
                if let Ok(snap) = collector.sample_with_options(opts) {
                    let topo = collector.cpu_topology().clone();
                    let sum = runtime.process_tick(&snap, &topo);
                    self.active_restraints = sum.active_restraints;
                    self.enforced_restraints = sum.enforced_restraints;
                    self.snapshot = snap;
                }
            }
        }
        let max_idx = self.snapshot.processes.len().saturating_sub(1);
        self.selected_row = self.selected_row.min(max_idx);
        self.proc_scroll = self.proc_scroll.min(max_idx);
    }

    fn toggle_mode(&mut self) {
        let next_dry = !self.is_dry_run();
        match &mut self.backend {
            GuiBackend::ServiceClient { pipe, dry_run, .. } => {
                match request_set_dry_run(pipe, next_dry) {
                    Ok(()) => {
                        *dry_run = next_dry;
                        self.toast = if next_dry {
                            "Service switched to DRY-RUN".into()
                        } else {
                            "Service switched to ENFORCE".into()
                        };
                    }
                    Err(e) => self.toast = format!("set_dry_run error: {e}"),
                }
            }
            GuiBackend::Standalone { runtime, .. } => {
                runtime.set_dry_run(next_dry);
                self.toast = if next_dry {
                    "Standalone Governor -> DRY-RUN".into()
                } else {
                    "Standalone Governor -> ENFORCE".into()
                };
            }
        }
    }

    fn restore_all(&mut self) {
        match &mut self.backend {
            GuiBackend::ServiceClient { pipe, .. } => match request_restore_all(pipe) {
                Ok(()) => self.toast = "Service RestoreAll requested".into(),
                Err(e) => self.toast = format!("RestoreAll error: {e}"),
            },
            GuiBackend::Standalone { runtime, .. } => {
                let res = runtime.restore_all(unix_now_ms());
                self.active_restraints = runtime.active_restraint_count();
                self.enforced_restraints = runtime.enforced_restraint_count();
                self.toast = format!("Restored {} process adjustment(s)", res.len());
            }
        }
    }

    fn scroll_rows(&mut self, delta: isize) {
        let max_idx = self.snapshot.processes.len().saturating_sub(1);
        let next = (self.selected_row as isize + delta).clamp(0, max_idx as isize) as usize;
        self.selected_row = next;
        if next < self.proc_scroll {
            self.proc_scroll = next;
        } else if next >= self.proc_scroll + 12 {
            self.proc_scroll = next.saturating_sub(11);
        }
    }

    fn handle_click(&mut self, x: i32, y: i32, hits: &[HitRect]) -> bool {
        let Some(hit) = hits.iter().rev().find(|r| r.contains(x, y)) else {
            return false;
        };
        match hit.target {
            HitTarget::ToggleMode => self.toggle_mode(),
            HitTarget::RestoreAll => self.restore_all(),
            HitTarget::TogglePause => {
                self.paused = !self.paused;
                self.toast = if self.paused {
                    "Live telemetry paused (press Space or RESUME)".into()
                } else {
                    "Live telemetry resumed".into()
                };
            }
            HitTarget::SortBy(sort) => {
                self.sort_by = sort;
                self.proc_scroll = 0;
                self.selected_row = 0;
                self.toast = format!("Sorted live processes by {}", sort.label());
            }
            HitTarget::SelectProcessRow(idx) => {
                self.selected_row = idx;
                if let Some(p) = self.sorted_processes().get(idx) {
                    self.toast = format!(
                        "Selected {} (PID {}) · CPU {:.1}% · RSS {:.1} MiB · Handles {}",
                        p.name,
                        p.identity.pid,
                        p.cpu_percent,
                        p.working_set_bytes as f64 / (1024.0 * 1024.0),
                        p.handle_count
                    );
                }
            }
        }
        true
    }
}

impl Drop for GuiApp {
    fn drop(&mut self) {
        if let GuiBackend::Standalone { runtime, .. } = &mut self.backend {
            if runtime.has_any_enforced_os_state() {
                let _ = runtime.restore_all(unix_now_ms());
            }
        }
    }
}

/// Runs the lightweight native Win32 GDI desktop GUI (`wtm gui`).
pub fn run_gui(opts: GuiOptions) -> Result<(), Box<dyn std::error::Error>> {
    let mut app = GuiApp::new(&opts)?;
    let visible = opts.headless_ticks == 0 && opts.screenshot.is_none();
    let mut win = NativeWindow::create("TaskGov-RS v0.3 — Resource Governor", 1280, 820, visible)?;
    let tick_rate = Duration::from_millis(opts.interval_ms.max(100));

    let (w0, h0) = win.client_size();
    let (ops0, mut hits) = app.build_frame(w0, h0);
    win.render_ops(&ops0)?;

    if opts.headless_ticks > 0 || opts.screenshot.is_some() {
        let ticks = opts
            .headless_ticks
            .max(if opts.screenshot.is_some() { 4 } else { 0 });
        let gdi_start = current_gdi_object_count();
        for _ in 0..ticks {
            std::thread::sleep(tick_rate);
            let _ = win.poll_events();
            app.refresh();
            let (w, h) = win.client_size();
            let (ops, _) = app.build_frame(w, h);
            win.render_ops(&ops)?;
        }
        if let Some(path) = &opts.screenshot {
            let (w, h) = win.client_size();
            let (ops, _) = app.build_frame(w, h);
            win.render_ops_to_bmp(&ops, path)?;
        }
        let gdi_end = current_gdi_object_count();
        println!(
            "GUI_HEADLESS_OK mode={} ticks={} procs={} ui_rss_mib={:.2} ui_handles={} gdi_start={} gdi_end={}",
            if app.is_service_client() {
                "service_ipc"
            } else {
                "standalone"
            },
            ticks,
            app.snapshot.processes.len(),
            app.ui_rss_bytes as f64 / (1024.0 * 1024.0),
            app.ui_handles,
            gdi_start,
            gdi_end
        );
        return Ok(());
    }

    let mut last_tick = Instant::now();
    loop {
        let mut should_redraw = false;
        for ev in win.poll_events() {
            match ev {
                GuiEvent::CloseRequested | GuiEvent::Escape | GuiEvent::KeyChar('q') => {
                    return Ok(());
                }
                GuiEvent::KeyChar('e') => {
                    app.toggle_mode();
                    should_redraw = true;
                }
                GuiEvent::KeyChar('x') => {
                    app.restore_all();
                    should_redraw = true;
                }
                GuiEvent::KeyChar(' ') => {
                    app.paused = !app.paused;
                    app.toast = if app.paused {
                        "Live telemetry paused".into()
                    } else {
                        "Live telemetry resumed".into()
                    };
                    should_redraw = true;
                }
                GuiEvent::KeyChar('c') => {
                    app.sort_by = GuiSort::Cpu;
                    should_redraw = true;
                }
                GuiEvent::KeyChar('m') => {
                    app.sort_by = GuiSort::Memory;
                    should_redraw = true;
                }
                GuiEvent::KeyChar('h') => {
                    app.sort_by = GuiSort::Handles;
                    should_redraw = true;
                }
                GuiEvent::KeyChar('p') => {
                    app.sort_by = GuiSort::Pid;
                    should_redraw = true;
                }
                GuiEvent::Up => {
                    app.scroll_rows(-1);
                    should_redraw = true;
                }
                GuiEvent::Down => {
                    app.scroll_rows(1);
                    should_redraw = true;
                }
                GuiEvent::Wheel { delta } if delta != 0 => {
                    app.scroll_rows(if delta > 0 { -2 } else { 2 });
                    should_redraw = true;
                }
                GuiEvent::Wheel { .. } => {}
                GuiEvent::Click { x, y } => {
                    if app.handle_click(x, y, &hits) {
                        should_redraw = true;
                    }
                }
                GuiEvent::KeyChar('r') | GuiEvent::Repaint => {
                    if ev == GuiEvent::KeyChar('r') {
                        app.refresh();
                    }
                    should_redraw = true;
                }
                GuiEvent::KeyChar(_) => {}
            }
        }
        if !app.paused && last_tick.elapsed() >= tick_rate {
            app.refresh();
            last_tick = Instant::now();
            should_redraw = true;
        }
        if should_redraw {
            let (w, h) = win.client_size();
            let (ops, next_hits) = app.build_frame(w, h);
            hits = next_hits;
            win.render_ops(&ops)?;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}
