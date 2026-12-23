//! Lightweight native Win32 Desktop application (`wtm gui`) — `#![forbid(unsafe_code)]`.
//!
//! Attaches as a thin client to a running `wtm service` over Named Pipe IPC (or runs standalone),
//! renders a perceptual OKLCH Light/Dark Windows 11 desktop shell with bilingual VI/EN copy,
//! living Wiii Lab × TaskGov `Neko Peek` brand telemetry, real live search, Ports inspector,
//! interactive Zero-TOCTOU process controls, and closed-form spring physics (`0%` extra idle CPU).

mod charts;
mod draw;
mod i18n;
mod icons;
mod inspector;
mod palette;
mod processes;
mod runner;
mod spring;
mod state;
mod theme;
mod views;
mod welcome;

use std::borrow::Cow;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use taskgov_core::{
    CpuTopologySnapshot, HandleSummary, PortEntry, SampleOptions, SystemCollector, SystemSnapshot,
    SystemTelemetrySample,
};
use taskgov_policy::{GovernorConfig, GovernorDecision, GovernorRuntime, ManualActionKind};
use taskgov_sys::{current_gdi_object_count, query_self_metrics};

pub use self::i18n::Locale;
pub use self::palette::ThemeMode;
pub use self::runner::run_gui;
pub use self::theme::GuiView;

use self::i18n::{format_manual_action_toast, strings};
use self::palette::ThemePalette;
use self::state::{mark_onboarding_complete, should_show_welcome, GuiMotion, UiPrefs};
use self::theme::{GuiOverlay, GuiSort, HitRect, HitTarget, WelcomeStage};
use crate::format::unix_now_ms;
use crate::service_ipc::{
    fetch_inspect_handles, fetch_ports, fetch_tui_state, probe_service_pipe,
    request_process_action, request_restore_all, request_set_dry_run,
};

const INSPECTOR_SPARK_CAP: usize = 32;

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
    pub theme_override: Option<ThemeMode>,
    pub lang_override: Option<Locale>,
}

enum GuiBackend {
    ServiceClient {
        pipe: String,
        topology: CpuTopologySnapshot,
        dry_run: bool,
        last_tick_count: u64,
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

struct GuiApp {
    backend: GuiBackend,
    snapshot: SystemSnapshot,
    active_restraints: usize,
    enforced_restraints: usize,
    manual_restrained_pids: Vec<u32>,
    ui_rss_bytes: u64,
    ui_handles: u32,
    ui_gdi_objects: u32,
    active_view: GuiView,
    sort_by: GuiSort,
    proc_scroll: usize,
    search_query: String,
    search_focused: bool,
    ports_cache: Vec<PortEntry>,
    ports_listen_only: bool,
    ports_scroll: usize,
    last_ports_poll: Option<Instant>,
    inspector_handles: Option<(u32, Option<HandleSummary>)>,
    inspector_cpu_history: VecDeque<f64>,
    overlay: GuiOverlay,
    show_all_rows: bool,
    paused: bool,
    prefs: UiPrefs,
    hovered_target: Option<HitTarget>,
    cursor_pos: Option<(i32, i32)>,
    motion: GuiMotion,
    toast: String,
    toast_ok: bool,
    toast_expires_at: Option<Instant>,
    theme_dirty: bool,
}

fn live_gauge_norms(snap: &SystemSnapshot) -> (f64, f64, f64, f64) {
    let s = snap.sample;
    let cpu = (s.total_cpu_percent as f64 / 100.0).clamp(0.0, 1.0);
    let mem = (s.memory_load_percent as f64 / 100.0).clamp(0.0, 1.0);
    let gpu = (s.gpu_percent.unwrap_or(0.0) as f64 / 100.0).clamp(0.0, 1.0);
    let resp = s
        .conformal_latency
        .map(|c| (c.conformal_upper_ms / (c.budget_ms.max(0.5) * 1.5)).clamp(0.0, 1.0))
        .unwrap_or(0.0);
    (cpu, mem, gpu, resp)
}

impl GuiApp {
    fn new(opts: &GuiOptions) -> Result<Self, Box<dyn std::error::Error>> {
        let self_m = query_self_metrics().ok();
        let ui_rss_bytes = self_m.map(|m| m.working_set_bytes).unwrap_or(0);
        let ui_handles = self_m.map(|m| m.handle_count).unwrap_or(0);
        let ui_gdi_objects = current_gdi_object_count();
        let overlay = if should_show_welcome(opts) {
            GuiOverlay::Welcome(WelcomeStage::Intro)
        } else {
            GuiOverlay::None
        };
        let prefs = UiPrefs::load_with_overrides(opts.theme_override, opts.lang_override);

        let mut app = if !opts.standalone && opts.config.is_none() && probe_service_pipe(&opts.pipe)
        {
            if let Ok(mut st) = fetch_tui_state(&opts.pipe) {
                if opts.enforce && st.dry_run && request_set_dry_run(&opts.pipe, false).is_ok() {
                    st.dry_run = false;
                }
                let q0 = st
                    .snapshot
                    .sample
                    .conformal_latency
                    .map(|c| c.conformal_upper_ms)
                    .unwrap_or(0.0);
                let (c0, m0, g0, r0) = live_gauge_norms(&st.snapshot);
                Some(Self {
                    backend: GuiBackend::ServiceClient {
                        pipe: opts.pipe.clone(),
                        topology: st.topology,
                        dry_run: st.dry_run,
                        last_tick_count: st.tick_count,
                        history: st.history,
                        decisions: st.decisions,
                        connected: true,
                    },
                    snapshot: st.snapshot,
                    active_restraints: st.active_restraints,
                    enforced_restraints: st.enforced_restraints,
                    manual_restrained_pids: st.manual_restrained_pids,
                    ui_rss_bytes,
                    ui_handles,
                    ui_gdi_objects,
                    active_view: opts.initial_view,
                    sort_by: GuiSort::Cpu,
                    proc_scroll: 0,
                    search_query: String::new(),
                    search_focused: false,
                    ports_cache: Vec::new(),
                    ports_listen_only: false,
                    ports_scroll: 0,
                    last_ports_poll: None,
                    inspector_handles: None,
                    inspector_cpu_history: VecDeque::with_capacity(INSPECTOR_SPARK_CAP),
                    overlay,
                    show_all_rows: false,
                    paused: false,
                    prefs,
                    hovered_target: None,
                    cursor_pos: None,
                    motion: GuiMotion::new(opts.initial_view, q0, c0, m0, g0, r0),
                    toast: String::new(),
                    toast_ok: true,
                    toast_expires_at: None,
                    theme_dirty: true,
                })
            } else {
                None
            }
        } else {
            None
        };

        if app.is_none() {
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
            let q0 = snapshot
                .sample
                .conformal_latency
                .map(|c| c.conformal_upper_ms)
                .unwrap_or(0.0);
            let (c0, m0, g0, r0) = live_gauge_norms(&snapshot);

            app = Some(Self {
                backend: GuiBackend::Standalone {
                    collector: Box::new(collector),
                    runtime: Box::new(runtime),
                    sample_opts,
                },
                snapshot,
                active_restraints: 0,
                enforced_restraints: 0,
                manual_restrained_pids: Vec::new(),
                ui_rss_bytes,
                ui_handles,
                ui_gdi_objects,
                active_view: opts.initial_view,
                sort_by: GuiSort::Cpu,
                proc_scroll: 0,
                search_query: String::new(),
                search_focused: false,
                ports_cache: Vec::new(),
                ports_listen_only: false,
                ports_scroll: 0,
                last_ports_poll: None,
                inspector_handles: None,
                inspector_cpu_history: VecDeque::with_capacity(INSPECTOR_SPARK_CAP),
                overlay,
                show_all_rows: false,
                paused: false,
                prefs,
                hovered_target: None,
                cursor_pos: None,
                motion: GuiMotion::new(opts.initial_view, q0, c0, m0, g0, r0),
                toast: String::new(),
                toast_ok: true,
                toast_expires_at: None,
                theme_dirty: true,
            });
        }

        let mut app = app.ok_or("failed to initialize GuiApp")?;
        if app.active_view == GuiView::Ports {
            app.refresh_ports_now();
        }
        Ok(app)
    }

    pub(super) fn palette(&self) -> ThemePalette {
        ThemePalette::for_mode(self.prefs.theme)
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

    pub(super) fn is_manually_restrained(&self, pid: u32) -> bool {
        self.manual_restrained_pids.contains(&pid)
    }

    pub(super) fn topology_logical_count(&self) -> usize {
        match &self.backend {
            GuiBackend::ServiceClient { topology, .. } => topology.logical_count,
            GuiBackend::Standalone { collector, .. } => collector.cpu_topology().logical_count,
        }
    }

    pub(super) fn decisions_len(&self) -> usize {
        match &self.backend {
            GuiBackend::ServiceClient { decisions, .. } => decisions.len(),
            GuiBackend::Standalone { runtime, .. } => runtime.decision_log().len(),
        }
    }

    pub(super) fn history_samples(&self) -> Cow<'_, [SystemTelemetrySample]> {
        match &self.backend {
            GuiBackend::ServiceClient { history, .. } => Cow::Borrowed(history.as_slice()),
            GuiBackend::Standalone { collector, .. } => {
                Cow::Owned(collector.history().iter().copied().collect())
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

    pub(super) fn filtered_ports(&self) -> Vec<&PortEntry> {
        self.ports_cache
            .iter()
            .filter(|p| {
                !self.ports_listen_only
                    || p.state
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case("LISTEN"))
            })
            .collect()
    }

    fn set_toast(&mut self, msg: impl Into<String>, ok: bool) {
        self.toast = msg.into();
        self.toast_ok = ok;
        self.toast_expires_at = if self.toast.is_empty() {
            None
        } else {
            Some(Instant::now() + Duration::from_secs(6))
        };
    }

    fn open_inspector_for_pid(&mut self, pid: u32) {
        self.active_view = GuiView::Processes;
        self.motion
            .nav_pill_y
            .set_target(GuiView::Processes.nav_pill_y());
        self.search_focused = false;
        self.overlay = GuiOverlay::Inspector(pid);
        self.inspector_cpu_history.clear();
        if let Some(p) = self
            .snapshot
            .processes
            .iter()
            .find(|p| p.identity.pid == pid)
        {
            self.inspector_cpu_history.push_back(p.cpu_percent as f64);
        }
        self.inspector_handles = None;
        self.refresh_inspector_handles(pid);
    }

    fn refresh_inspector_handles(&mut self, pid: u32) {
        let fetched = match &mut self.backend {
            GuiBackend::ServiceClient { pipe, .. } => fetch_inspect_handles(pipe, pid).ok(),
            GuiBackend::Standalone { collector, .. } => {
                collector.inspect_process_handles(pid, 8).ok()
            }
        };
        self.inspector_handles = Some((pid, fetched));
    }

    fn refresh_ports_now(&mut self) {
        let fetched = match &mut self.backend {
            GuiBackend::ServiceClient { pipe, .. } => fetch_ports(pipe).ok(),
            GuiBackend::Standalone { collector, .. } => {
                collector.snapshot_ports(&self.snapshot.processes).ok()
            }
        };
        if let Some(mut ports) = fetched {
            ports.truncate(1500);
            self.ports_cache = ports;
            self.last_ports_poll = Some(Instant::now());
        }
    }

    fn execute_manual_action(&mut self, pid: u32, action: ManualActionKind) {
        let locale = self.prefs.locale;
        let res = match &mut self.backend {
            GuiBackend::ServiceClient { pipe, .. } => request_process_action(pipe, pid, action),
            GuiBackend::Standalone { runtime, .. } => {
                let r =
                    runtime.execute_manual_action(pid, action, Some(&self.snapshot), unix_now_ms());
                self.active_restraints = runtime.active_restraint_count();
                self.enforced_restraints = runtime.enforced_restraint_count();
                self.manual_restrained_pids = runtime.manual_restrained_pids();
                Ok(r)
            }
        };
        match res {
            Ok(outcome) => {
                let msg = format_manual_action_toast(&outcome, locale);
                self.set_toast(msg, outcome.ok);
                if outcome.manually_restrained {
                    if !self.manual_restrained_pids.contains(&pid) {
                        self.manual_restrained_pids.push(pid);
                    }
                } else {
                    self.manual_restrained_pids.retain(|&p| p != pid);
                }
                let _ = self.refresh();
                if self.overlay.inspected_pid() == Some(pid) {
                    self.refresh_inspector_handles(pid);
                }
            }
            Err(err) => self.set_toast(err, false),
        }
    }

    /// Refreshes telemetry; returns `true` when visible data changed (enables zero-waste redraws).
    fn refresh(&mut self) -> bool {
        if let Ok(m) = query_self_metrics() {
            self.ui_rss_bytes = m.working_set_bytes;
            self.ui_handles = m.handle_count;
        }
        self.ui_gdi_objects = current_gdi_object_count();

        let changed = match &mut self.backend {
            GuiBackend::ServiceClient {
                pipe,
                topology,
                dry_run,
                last_tick_count,
                history,
                decisions,
                connected,
            } => match fetch_tui_state(pipe) {
                Ok(st) => {
                    let was_connected = *connected;
                    let is_new = !was_connected
                        || st.tick_count != *last_tick_count
                        || st.dry_run != *dry_run
                        || st.manual_restrained_pids != self.manual_restrained_pids
                        || st.decisions.len() != decisions.len();
                    *topology = st.topology;
                    *dry_run = st.dry_run;
                    *last_tick_count = st.tick_count;
                    *history = st.history;
                    *decisions = st.decisions;
                    *connected = true;
                    self.active_restraints = st.active_restraints;
                    self.enforced_restraints = st.enforced_restraints;
                    self.manual_restrained_pids = st.manual_restrained_pids;
                    self.snapshot = st.snapshot;
                    is_new
                }
                Err(err) => {
                    *connected = false;
                    self.set_toast(
                        format!("{}: {err}", strings(self.prefs.locale).conn_disconnected),
                        false,
                    );
                    true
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
                    self.manual_restrained_pids = runtime.manual_restrained_pids();
                    self.snapshot = snap;
                    true
                } else {
                    false
                }
            }
        };

        if let Some(c) = self.snapshot.sample.conformal_latency {
            if self.active_view == GuiView::Diagnostics && !self.overlay.is_welcome() {
                if (self.motion.ruler_q_hat.value() - c.conformal_upper_ms).abs() >= 0.03 {
                    self.motion.ruler_q_hat.set_target(c.conformal_upper_ms);
                }
            } else {
                self.motion.ruler_q_hat.snap(c.conformal_upper_ms);
            }
        }
        let (c_n, m_n, g_n, r_n) = live_gauge_norms(&self.snapshot);
        self.motion.update_live_gauges(
            self.active_view == GuiView::Processes && !self.overlay.is_welcome(),
            c_n,
            m_n,
            g_n,
            r_n,
        );

        if let Some(pid) = self.overlay.inspected_pid() {
            if let Some(p) = self
                .snapshot
                .processes
                .iter()
                .find(|p| p.identity.pid == pid)
            {
                if self.inspector_cpu_history.len() >= INSPECTOR_SPARK_CAP {
                    self.inspector_cpu_history.pop_front();
                }
                self.inspector_cpu_history.push_back(p.cpu_percent as f64);
            }
        }

        if self.active_view == GuiView::Ports
            && self
                .last_ports_poll
                .is_none_or(|ts| ts.elapsed() >= Duration::from_secs(3))
        {
            self.refresh_ports_now();
            return true;
        }
        changed
    }

    fn select_view(&mut self, v: GuiView) {
        self.active_view = v;
        self.search_focused = false;
        self.motion.nav_pill_y.set_target(v.nav_pill_y());
        if v == GuiView::Ports {
            self.ports_scroll = 0;
            self.refresh_ports_now();
        }
    }

    fn toggle_theme(&mut self) {
        self.prefs.theme = self.prefs.theme.toggle();
        self.prefs.save();
        self.theme_dirty = true;
    }

    fn toggle_locale(&mut self) {
        self.prefs.locale = self.prefs.locale.toggle();
        self.prefs.save();
        self.toast.clear();
        self.toast_expires_at = None;
    }

    fn toggle_mode(&mut self) {
        let next_dry = !self.is_dry_run();
        let t = strings(self.prefs.locale);
        match &mut self.backend {
            GuiBackend::ServiceClient { pipe, dry_run, .. } => {
                match request_set_dry_run(pipe, next_dry) {
                    Ok(()) => {
                        *dry_run = next_dry;
                        self.set_toast(
                            if next_dry {
                                t.toast_protection_paused
                            } else {
                                t.toast_protection_enabled
                            },
                            true,
                        );
                    }
                    Err(e) => self.set_toast(e, false),
                }
            }
            GuiBackend::Standalone { runtime, .. } => {
                runtime.set_dry_run(next_dry);
                self.set_toast(
                    if next_dry {
                        t.toast_protection_paused
                    } else {
                        t.toast_protection_enabled
                    },
                    true,
                );
            }
        }
    }

    fn restore_all(&mut self) {
        let t = strings(self.prefs.locale);
        match &mut self.backend {
            GuiBackend::ServiceClient { pipe, .. } => match request_restore_all(pipe) {
                Ok(()) => {
                    self.manual_restrained_pids.clear();
                    self.set_toast(t.toast_restored_defaults, true);
                }
                Err(e) => self.set_toast(e, false),
            },
            GuiBackend::Standalone { runtime, .. } => {
                let _ = runtime.restore_all(unix_now_ms());
                self.active_restraints = runtime.active_restraint_count();
                self.enforced_restraints = runtime.enforced_restraint_count();
                self.manual_restrained_pids = runtime.manual_restrained_pids();
                self.set_toast(t.toast_restored_defaults, true);
            }
        }
    }

    fn scroll_active_list(&mut self, delta: isize) {
        match self.active_view {
            GuiView::Processes => {
                let total = self.sorted_processes().len();
                let cap = if self.show_all_rows || !self.search_query.is_empty() {
                    total
                } else {
                    25.min(total)
                };
                let max_idx = cap.saturating_sub(1);
                self.proc_scroll =
                    (self.proc_scroll as isize + delta).clamp(0, max_idx as isize) as usize;
            }
            GuiView::Ports => {
                let max_idx = self.filtered_ports().len().saturating_sub(1);
                self.ports_scroll =
                    (self.ports_scroll as isize + delta).clamp(0, max_idx as isize) as usize;
            }
            _ => {}
        }
    }

    fn handle_hover(&mut self, x: i32, y: i32, hits: &[HitRect]) -> bool {
        let prev_cursor = self.cursor_pos;
        self.cursor_pos = Some((x, y));
        let next = hits
            .iter()
            .rev()
            .find(|r| r.contains(x, y))
            .map(|r| r.target);
        if next != self.hovered_target {
            self.hovered_target = next;
            if next.is_some() {
                self.motion.hover_blend.snap(0.25);
                self.motion.hover_blend.set_target(1.0);
            } else {
                self.motion.hover_blend.snap(0.0);
            }
            return true;
        }
        self.active_view == GuiView::Performance && prev_cursor != self.cursor_pos
    }

    fn handle_click(&mut self, x: i32, y: i32, hits: &[HitRect]) -> bool {
        let Some(hit) = hits.iter().rev().find(|r| r.contains(x, y)) else {
            if self.search_focused {
                self.search_focused = false;
                return true;
            }
            return false;
        };
        if !matches!(hit.target, HitTarget::FocusSearch | HitTarget::ClearSearch) {
            self.search_focused = false;
        }
        match hit.target {
            HitTarget::SelectView(v) => self.select_view(v),
            HitTarget::ToggleMode => self.toggle_mode(),
            HitTarget::RestoreAll => self.restore_all(),
            HitTarget::ToggleTheme => self.toggle_theme(),
            HitTarget::ToggleLocale => self.toggle_locale(),
            HitTarget::TogglePause => {
                self.paused = !self.paused;
                if self.paused {
                    self.set_toast(strings(self.prefs.locale).toast_sampling_paused, true);
                } else {
                    self.toast.clear();
                    self.toast_expires_at = None;
                }
            }
            HitTarget::OpenWelcome => {
                self.overlay = GuiOverlay::Welcome(WelcomeStage::Intro);
                self.motion.welcome_slide.snap(0.0);
            }
            HitTarget::SortBy(sort) => {
                self.sort_by = sort;
                self.proc_scroll = 0;
            }
            HitTarget::FocusSearch => {
                self.search_focused = true;
            }
            HitTarget::ClearSearch => {
                self.search_query.clear();
                self.proc_scroll = 0;
            }
            HitTarget::SelectProcessRow(idx) => {
                if let Some(pid) = self.sorted_processes().get(idx).map(|p| p.identity.pid) {
                    if self.overlay.inspected_pid() == Some(pid) {
                        self.overlay = GuiOverlay::None;
                    } else {
                        self.open_inspector_for_pid(pid);
                    }
                }
            }
            HitTarget::InspectRow { pid, .. } => self.open_inspector_for_pid(pid),
            HitTarget::ManualAction(pid, action) => self.execute_manual_action(pid, action),
            HitTarget::CloseInspector => self.overlay = GuiOverlay::None,
            HitTarget::ToggleShowMore => self.show_all_rows = !self.show_all_rows,
            HitTarget::TogglePortsListen => {
                self.ports_listen_only = !self.ports_listen_only;
                self.ports_scroll = 0;
            }
            HitTarget::RefreshPorts => self.refresh_ports_now(),
            HitTarget::WelcomeNext => {
                self.overlay = GuiOverlay::Welcome(WelcomeStage::Setup);
                self.motion.welcome_slide.set_target(1.0);
            }
            HitTarget::WelcomeBack => {
                self.overlay = GuiOverlay::Welcome(WelcomeStage::Intro);
                self.motion.welcome_slide.set_target(0.0);
            }
            HitTarget::WelcomeToggleMode => self.toggle_mode(),
            HitTarget::WelcomeSkip | HitTarget::WelcomeFinish => {
                mark_onboarding_complete();
                self.overlay = GuiOverlay::None;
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
