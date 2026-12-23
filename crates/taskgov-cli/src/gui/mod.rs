//! Lightweight native Win32 Desktop application (`wtm gui`) — `#![forbid(unsafe_code)]`.
//!
//! Attaches as a thin client to a running `wtm service` over Named Pipe IPC (or runs standalone),
//! renders a perceptual OKLCH Light/Dark Windows 11 desktop shell with bilingual VI/EN copy,
//! living Wiii Lab × TaskGov `Neko Peek` brand telemetry, real live search, Ports inspector,
//! interactive Zero-TOCTOU process controls, and closed-form spring physics (`0%` extra idle CPU).

mod analytics;
mod charts;
mod draw;
mod grouping;
mod i18n;
mod i18n_fmt;
mod icons;
mod input;
mod inspector;
mod palette;
mod palette_modal;
mod processes;
mod processes_rows;
mod runner;
mod sidebar;
mod sidebar_pulse;
mod spring;
mod state;
mod system_views;
mod theme;
mod views;
mod views_ops;
mod wait_view;
mod welcome;

use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use taskgov_core::{
    CpuTopologySnapshot, HandleSummary, PortEntry, ProcessIdentity, ProcessWaitDetail,
    SampleOptions, StartupAppEntry, SystemCollector, SystemSnapshot, SystemTelemetrySample,
    WindowsServiceEntry,
};
use taskgov_policy::{GovernorConfig, GovernorDecision, GovernorRuntime, ManualActionKind};
use taskgov_sys::{current_gdi_object_count, query_self_metrics};

pub use self::i18n::Locale;
pub use self::palette::ThemeMode;
pub use self::runner::run_gui;
pub use self::theme::GuiView;

use self::grouping::ProcessMetaCache;
use self::i18n::{format_manual_action_toast, strings};
use self::palette::ThemePalette;
use self::state::{should_show_welcome, GuiMotion, UiPrefs};
use self::theme::{
    GuiOverlay, GuiSort, HitTarget, ProcCategoryFilter, ProcViewMode, ServicesFilter, WelcomeStage,
};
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
    pub palette: bool,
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
    proc_view_mode: ProcViewMode,
    proc_category: ProcCategoryFilter,
    expanded_groups: HashSet<String>,
    meta_cache: ProcessMetaCache,
    terminate_confirm: Option<ProcessIdentity>,
    proc_scroll: usize,
    search_query: String,
    search_focused: bool,
    palette_query: String,
    palette_selected: usize,
    ports_cache: Vec<PortEntry>,
    ports_listen_only: bool,
    ports_scroll: usize,
    last_ports_poll: Option<Instant>,
    wait_selected: Option<ProcessIdentity>,
    wait_detail: Option<ProcessWaitDetail>,
    wait_thread_scroll: usize,
    startup_cache: Vec<StartupAppEntry>,
    startup_scroll: usize,
    services_cache: Vec<WindowsServiceEntry>,
    services_filter: ServicesFilter,
    services_scroll: usize,
    inspector_handles: Option<(u32, Option<HandleSummary>)>,
    inspector_cpu_history: VecDeque<f64>,
    overlay: GuiOverlay,
    sidebar_collapsed: bool,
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
        let overlay = if opts.palette {
            GuiOverlay::CommandPalette
        } else if should_show_welcome(opts) {
            GuiOverlay::Welcome(WelcomeStage::Intro)
        } else {
            GuiOverlay::None
        };
        let prefs = UiPrefs::load_with_overrides(opts.theme_override, opts.lang_override);

        let (backend, snapshot, active_restraints, enforced_restraints, manual_restrained_pids) =
            if !opts.standalone && opts.config.is_none() && probe_service_pipe(&opts.pipe) {
                if let Ok(mut st) = fetch_tui_state(&opts.pipe) {
                    if opts.enforce && st.dry_run && request_set_dry_run(&opts.pipe, false).is_ok()
                    {
                        st.dry_run = false;
                    }
                    let b = GuiBackend::ServiceClient {
                        pipe: opts.pipe.clone(),
                        topology: st.topology,
                        dry_run: st.dry_run,
                        last_tick_count: st.tick_count,
                        history: st.history,
                        decisions: st.decisions,
                        connected: true,
                    };
                    (
                        Some(b),
                        Some(st.snapshot),
                        st.active_restraints,
                        st.enforced_restraints,
                        st.manual_restrained_pids,
                    )
                } else {
                    (None, None, 0, 0, Vec::new())
                }
            } else {
                (None, None, 0, 0, Vec::new())
            };

        let (backend, snapshot) = match (backend, snapshot) {
            (Some(b), Some(s)) => (b, s),
            _ => {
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
                let snap = collector.sample_with_options(sample_opts)?;
                (
                    GuiBackend::Standalone {
                        collector: Box::new(collector),
                        runtime: Box::new(runtime),
                        sample_opts,
                    },
                    snap,
                )
            }
        };

        let q0 = snapshot
            .sample
            .conformal_latency
            .map(|c| c.conformal_upper_ms)
            .unwrap_or(0.0);
        let (c0, m0, g0, r0) = live_gauge_norms(&snapshot);
        let mut app = Self {
            backend,
            snapshot,
            active_restraints,
            enforced_restraints,
            manual_restrained_pids,
            ui_rss_bytes,
            ui_handles,
            ui_gdi_objects,
            active_view: opts.initial_view,
            sort_by: GuiSort::Cpu,
            proc_view_mode: ProcViewMode::Grouped,
            proc_category: ProcCategoryFilter::All,
            expanded_groups: HashSet::new(),
            meta_cache: ProcessMetaCache::default(),
            terminate_confirm: None,
            proc_scroll: 0,
            search_query: String::new(),
            search_focused: false,
            palette_query: String::new(),
            palette_selected: 0,
            ports_cache: Vec::new(),
            ports_listen_only: false,
            ports_scroll: 0,
            last_ports_poll: None,
            wait_selected: None,
            wait_detail: None,
            wait_thread_scroll: 0,
            startup_cache: Vec::new(),
            startup_scroll: 0,
            services_cache: Vec::new(),
            services_filter: ServicesFilter::All,
            services_scroll: 0,
            inspector_handles: None,
            inspector_cpu_history: VecDeque::with_capacity(INSPECTOR_SPARK_CAP),
            overlay,
            sidebar_collapsed: false,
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
        };
        app.warm_visible_process_metadata();
        match app.active_view {
            GuiView::Ports => app.refresh_ports_now(),
            GuiView::WaitChains => app.ensure_wait_selection(),
            GuiView::Startup => app.refresh_startup_now(),
            GuiView::Services => app.refresh_services_now(),
            _ => {}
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

    fn set_toast(&mut self, msg: impl Into<String>, ok: bool) {
        self.toast = msg.into();
        self.toast_ok = ok;
        self.toast_expires_at = if self.toast.is_empty() {
            None
        } else {
            Some(Instant::now() + Duration::from_secs(6))
        };
    }

    fn warm_visible_process_metadata(&mut self) {
        let mut by_load: Vec<usize> = (0..self.snapshot.processes.len()).collect();
        by_load.sort_by(|&a, &b| {
            let pa = &self.snapshot.processes[a];
            let pb = &self.snapshot.processes[b];
            pb.cpu_percent
                .total_cmp(&pa.cpu_percent)
                .then_with(|| pb.working_set_bytes.cmp(&pa.working_set_bytes))
        });
        let top_refs: Vec<&taskgov_core::ProcessSnapshot> = by_load
            .into_iter()
            .take(36)
            .map(|i| &self.snapshot.processes[i])
            .collect();
        self.meta_cache.warm_visible(&top_refs, 36);
    }

    fn open_inspector_for_identity(&mut self, id: ProcessIdentity) {
        self.active_view = GuiView::Processes;
        self.motion
            .nav_pill_y
            .set_target(GuiView::Processes.nav_pill_y());
        self.search_focused = false;
        self.terminate_confirm = None;
        self.overlay = GuiOverlay::Inspector(id);
        self.inspector_cpu_history.clear();
        if let Some(p) = self
            .snapshot
            .processes
            .iter()
            .find(|p| p.identity == id)
            .cloned()
        {
            self.inspector_cpu_history.push_back(p.cpu_percent as f64);
            let path = self.meta_cache.resolve_path(&p);
            let _ = self
                .meta_cache
                .resolve_description(&p.name, path.as_deref());
        }
        self.inspector_handles = None;
        self.refresh_inspector_handles(id.pid);
    }

    fn open_inspector_for_pid(&mut self, pid: u32) {
        if let Some(id) = self
            .snapshot
            .processes
            .iter()
            .find(|p| p.identity.pid == pid)
            .map(|p| p.identity)
        {
            self.open_inspector_for_identity(id);
        } else {
            self.set_toast(strings(self.prefs.locale).toast_action_not_found, false);
        }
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

    fn execute_manual_action(&mut self, id: ProcessIdentity, action: ManualActionKind) {
        let pid = id.pid;
        let expected_ct = Some(id.creation_time_100ns);
        let locale = self.prefs.locale;
        let res = match &mut self.backend {
            GuiBackend::ServiceClient { pipe, .. } => {
                request_process_action(pipe, pid, expected_ct, action)
            }
            GuiBackend::Standalone { runtime, .. } => {
                let r = runtime.execute_manual_action_verified(
                    pid,
                    expected_ct,
                    action,
                    Some(&self.snapshot),
                    unix_now_ms(),
                );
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
                if matches!(
                    action,
                    ManualActionKind::Terminate | ManualActionKind::TerminateTree
                ) && outcome.ok
                {
                    // Close Inspector immediately so ServiceClient / paused mode never shows a dead drawer.
                    self.overlay = GuiOverlay::None;
                    self.terminate_confirm = None;
                    self.inspector_handles = None;
                    self.inspector_cpu_history.clear();
                }
                let _ = self.refresh();
                if self.overlay.inspected_identity() == Some(id) {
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

        if let Some(id) = self.overlay.inspected_identity() {
            if let Some(p) = self.snapshot.processes.iter().find(|p| p.identity == id) {
                if self.inspector_cpu_history.len() >= INSPECTOR_SPARK_CAP {
                    self.inspector_cpu_history.pop_front();
                }
                self.inspector_cpu_history.push_back(p.cpu_percent as f64);
            } else {
                // Close stale inspector & disarm End Task immediately on exit OR PID recycling.
                self.overlay = GuiOverlay::None;
                self.terminate_confirm = None;
                self.inspector_handles = None;
                self.inspector_cpu_history.clear();
            }
        }

        self.warm_visible_process_metadata();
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

    pub(super) fn select_view(&mut self, v: GuiView) {
        self.active_view = v;
        self.search_focused = false;
        self.terminate_confirm = None;
        self.motion.nav_pill_y.set_target(v.nav_pill_y());
        match v {
            GuiView::Ports => {
                self.ports_scroll = 0;
                self.refresh_ports_now();
            }
            GuiView::WaitChains => self.ensure_wait_selection(),
            GuiView::Startup => {
                self.startup_scroll = 0;
                self.refresh_startup_now();
            }
            GuiView::Services => {
                self.services_scroll = 0;
                self.refresh_services_now();
            }
            _ => {}
        }
    }

    pub(super) fn toggle_theme(&mut self) {
        self.prefs.theme = self.prefs.theme.toggle();
        self.prefs.save();
        self.theme_dirty = true;
    }

    pub(super) fn toggle_locale(&mut self) {
        self.prefs.locale = self.prefs.locale.toggle();
        self.prefs.save();
        self.toast.clear();
        self.toast_expires_at = None;
    }

    pub(super) fn toggle_mode(&mut self) {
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

    pub(super) fn restore_all(&mut self) {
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
