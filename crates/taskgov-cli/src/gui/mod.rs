//! Lightweight native Win32 Desktop application (`wtm gui`) — `#![forbid(unsafe_code)]`.
//!
//! Attaches as a thin client to a running `wtm service` over Named Pipe IPC (or runs standalone),
//! renders a Windows 11 Dark-Titlebar desktop shell with sidebar navigation (`Processes`,
//! `Performance`, `Activity`, `Diagnostics`) and a Recordly-inspired 2-step first-run welcome
//! flow, staying under `< 12 MiB` UI RSS with strictly `0` GDI leaks.

mod charts;
mod draw;
mod theme;
mod views;
mod welcome;

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use taskgov_core::{
    CpuTopologySnapshot, SampleOptions, SystemCollector, SystemSnapshot, SystemTelemetrySample,
};
use taskgov_policy::{GovernorConfig, GovernorDecision, GovernorRuntime};
use taskgov_sys::{current_gdi_object_count, query_self_metrics, GuiEvent, NativeWindow};

pub use self::theme::GuiView;
use self::theme::{GuiSort, HitRect, HitTarget, WelcomeStage};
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
    pub welcome: bool,
    pub initial_view: GuiView,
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
    active_view: GuiView,
    sort_by: GuiSort,
    proc_scroll: usize,
    selected_pid: Option<u32>,
    show_all_rows: bool,
    paused: bool,
    show_welcome: bool,
    welcome_stage: WelcomeStage,
    toast: String,
}

fn onboarding_marker_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|d| d.join("TaskGov").join("onboarding.done"))
}

fn mark_onboarding_complete() {
    if let Some(p) = onboarding_marker_path() {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&p, "1");
    }
}

fn should_show_welcome(opts: &GuiOptions) -> bool {
    if opts.welcome {
        return true;
    }
    if opts.headless_ticks > 0 || opts.screenshot.is_some() {
        return false;
    }
    onboarding_marker_path()
        .map(|p| !p.is_file())
        .unwrap_or(false)
}

impl GuiApp {
    fn new(opts: &GuiOptions) -> Result<Self, Box<dyn std::error::Error>> {
        let self_m = query_self_metrics().ok();
        let ui_rss_bytes = self_m.map(|m| m.working_set_bytes).unwrap_or(0);
        let ui_handles = self_m.map(|m| m.handle_count).unwrap_or(0);
        let ui_gdi_objects = current_gdi_object_count();
        let show_welcome = should_show_welcome(opts);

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
                    active_view: opts.initial_view,
                    sort_by: GuiSort::Cpu,
                    proc_scroll: 0,
                    selected_pid: None,
                    show_all_rows: false,
                    paused: false,
                    show_welcome,
                    welcome_stage: WelcomeStage::Intro,
                    toast: String::new(),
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
            active_view: opts.initial_view,
            sort_by: GuiSort::Cpu,
            proc_scroll: 0,
            selected_pid: None,
            show_all_rows: false,
            paused: false,
            show_welcome,
            welcome_stage: WelcomeStage::Intro,
            toast: String::new(),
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

    pub(super) fn topology_logical_count(&self) -> usize {
        match &self.backend {
            GuiBackend::ServiceClient { topology, .. } => topology.logical_count,
            GuiBackend::Standalone { collector, .. } => collector.cpu_topology().logical_count,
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
                    self.toast = format!("Service unreachable: {err}");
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
    }

    fn toggle_mode(&mut self) {
        let next_dry = !self.is_dry_run();
        match &mut self.backend {
            GuiBackend::ServiceClient { pipe, dry_run, .. } => {
                match request_set_dry_run(pipe, next_dry) {
                    Ok(()) => {
                        *dry_run = next_dry;
                        self.toast = if next_dry {
                            "Protection paused (observe only)".into()
                        } else {
                            "Protection enabled".into()
                        };
                    }
                    Err(e) => self.toast = format!("Could not switch mode: {e}"),
                }
            }
            GuiBackend::Standalone { runtime, .. } => {
                runtime.set_dry_run(next_dry);
                self.toast = if next_dry {
                    "Protection paused (observe only)".into()
                } else {
                    "Protection enabled".into()
                };
            }
        }
    }

    fn restore_all(&mut self) {
        match &mut self.backend {
            GuiBackend::ServiceClient { pipe, .. } => match request_restore_all(pipe) {
                Ok(()) => self.toast = "Restored default priorities".into(),
                Err(e) => self.toast = format!("Restore failed: {e}"),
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
        let cap = if self.show_all_rows {
            self.snapshot.processes.len()
        } else {
            25.min(self.snapshot.processes.len())
        };
        let max_idx = cap.saturating_sub(1);
        self.proc_scroll = (self.proc_scroll as isize + delta).clamp(0, max_idx as isize) as usize;
    }

    fn handle_click(&mut self, x: i32, y: i32, hits: &[HitRect]) -> bool {
        let Some(hit) = hits.iter().rev().find(|r| r.contains(x, y)) else {
            return false;
        };
        match hit.target {
            HitTarget::SelectView(v) => {
                self.active_view = v;
                self.toast.clear();
            }
            HitTarget::ToggleMode => self.toggle_mode(),
            HitTarget::RestoreAll => self.restore_all(),
            HitTarget::TogglePause => {
                self.paused = !self.paused;
                self.toast = if self.paused {
                    "Live sampling paused".into()
                } else {
                    String::new()
                };
            }
            HitTarget::OpenWelcome => {
                self.welcome_stage = WelcomeStage::Intro;
                self.show_welcome = true;
            }
            HitTarget::SortBy(sort) => {
                self.sort_by = sort;
                self.proc_scroll = 0;
            }
            HitTarget::SelectProcessRow(idx) => {
                if let Some(p) = self.sorted_processes().get(idx) {
                    self.selected_pid = if self.selected_pid == Some(p.identity.pid) {
                        None
                    } else {
                        Some(p.identity.pid)
                    };
                }
            }
            HitTarget::CloseInspector => self.selected_pid = None,
            HitTarget::ToggleShowMore => self.show_all_rows = !self.show_all_rows,
            HitTarget::WelcomeNext => self.welcome_stage = WelcomeStage::Setup,
            HitTarget::WelcomeBack => self.welcome_stage = WelcomeStage::Intro,
            HitTarget::WelcomeToggleMode => self.toggle_mode(),
            HitTarget::WelcomeSkip | HitTarget::WelcomeFinish => {
                mark_onboarding_complete();
                self.show_welcome = false;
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

/// Runs the lightweight native Win32 desktop console (`wtm gui`).
pub fn run_gui(opts: GuiOptions) -> Result<(), Box<dyn std::error::Error>> {
    let mut app = GuiApp::new(&opts)?;
    let visible = opts.headless_ticks == 0 && opts.screenshot.is_none();
    let mut win = NativeWindow::create("TaskGov", 1220, 780, visible)?;
    let tick_rate = Duration::from_millis(opts.interval_ms.max(100));

    let (w0, h0) = win.client_size();
    let (ops0, mut hits) = app.build_frame(w0, h0);
    win.render_ops(&ops0)?;
    let _ = win.poll_events();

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
                GuiEvent::CloseRequested | GuiEvent::KeyChar('q') => return Ok(()),
                GuiEvent::Escape => {
                    if app.show_welcome {
                        mark_onboarding_complete();
                        app.show_welcome = false;
                        should_redraw = true;
                    } else if app.selected_pid.is_some() {
                        app.selected_pid = None;
                        should_redraw = true;
                    } else {
                        return Ok(());
                    }
                }
                GuiEvent::KeyChar('1') if !app.show_welcome => {
                    app.active_view = GuiView::Processes;
                    should_redraw = true;
                }
                GuiEvent::KeyChar('2') if !app.show_welcome => {
                    app.active_view = GuiView::Performance;
                    should_redraw = true;
                }
                GuiEvent::KeyChar('3') if !app.show_welcome => {
                    app.active_view = GuiView::Activity;
                    should_redraw = true;
                }
                GuiEvent::KeyChar('4') if !app.show_welcome => {
                    app.active_view = GuiView::Diagnostics;
                    should_redraw = true;
                }
                GuiEvent::KeyChar('e') if !app.show_welcome => {
                    app.toggle_mode();
                    should_redraw = true;
                }
                GuiEvent::KeyChar('x') if !app.show_welcome => {
                    app.restore_all();
                    should_redraw = true;
                }
                GuiEvent::KeyChar(' ') if !app.show_welcome => {
                    app.paused = !app.paused;
                    should_redraw = true;
                }
                GuiEvent::Up if !app.show_welcome => {
                    app.scroll_rows(-1);
                    should_redraw = true;
                }
                GuiEvent::Down if !app.show_welcome => {
                    app.scroll_rows(1);
                    should_redraw = true;
                }
                GuiEvent::Wheel { delta } if delta != 0 && !app.show_welcome => {
                    app.scroll_rows(if delta > 0 { -2 } else { 2 });
                    should_redraw = true;
                }
                GuiEvent::Up | GuiEvent::Down | GuiEvent::Wheel { .. } => {}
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
