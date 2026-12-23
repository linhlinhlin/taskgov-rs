//! Lightweight native Win32 Desktop application (`wtm gui`) — `#![forbid(unsafe_code)]`.
//!
//! Attaches as a thin client to a running `wtm service` over Named Pipe IPC (or runs standalone),
//! renders a perceptual OKLCH Light/Dark Windows 11 desktop shell with bilingual VI/EN copy,
//! geometric vector iconography, an exclusive typed modal state machine ([`GuiOverlay`]), and
//! event-driven closed-form spring physics (`0%` extra idle CPU, `10 -> 10` constant GDI handles).

mod charts;
mod draw;
mod i18n;
mod icons;
mod palette;
mod processes;
mod spring;
mod theme;
mod views;
mod welcome;

use std::borrow::Cow;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use taskgov_core::{
    CpuTopologySnapshot, SampleOptions, SystemCollector, SystemSnapshot, SystemTelemetrySample,
};
use taskgov_policy::{GovernorConfig, GovernorDecision, GovernorRuntime};
use taskgov_sys::{
    current_gdi_object_count, detect_windows_light_theme, detect_windows_ui_vietnamese,
    query_self_metrics, GuiEvent, NativeWindow,
};

pub use self::i18n::Locale;
pub use self::palette::ThemeMode;
pub use self::theme::GuiView;

use self::i18n::strings;
use self::palette::ThemePalette;
use self::spring::{Spring1D, SpringConfig};
use self::theme::{GuiOverlay, GuiSort, HitRect, HitTarget, WelcomeStage};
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
    pub theme_override: Option<ThemeMode>,
    pub lang_override: Option<Locale>,
}

/// Persisted user appearance & language preferences (`%LOCALAPPDATA%\TaskGov\prefs.ini`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UiPrefs {
    theme: ThemeMode,
    locale: Locale,
}

impl UiPrefs {
    fn path() -> Option<PathBuf> {
        std::env::var("LOCALAPPDATA")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .map(|d| d.join("TaskGov").join("prefs.ini"))
    }

    fn load_with_overrides(
        theme_override: Option<ThemeMode>,
        lang_override: Option<Locale>,
    ) -> Self {
        let mut theme = if detect_windows_light_theme() {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        let mut locale = if detect_windows_ui_vietnamese() {
            Locale::Vi
        } else {
            Locale::En
        };
        const MAX_PREFS_BYTES: u64 = 4_096;
        if let Some(p) = Self::path() {
            if fs::metadata(&p)
                .map(|m| m.len() <= MAX_PREFS_BYTES)
                .unwrap_or(false)
            {
                if let Ok(raw) = fs::read_to_string(&p) {
                    let parsed = Self::parse_ini(&raw);
                    if let Some(t) = parsed.0 {
                        theme = t;
                    }
                    if let Some(l) = parsed.1 {
                        locale = l;
                    }
                }
            }
        }
        Self {
            theme: theme_override.unwrap_or(theme),
            locale: lang_override.unwrap_or(locale),
        }
    }

    fn parse_ini(raw: &str) -> (Option<ThemeMode>, Option<Locale>) {
        let mut theme = None;
        let mut locale = None;
        let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        for line in cleaned.lines() {
            if let Some((k, v)) = line.split_once('=') {
                match k.trim() {
                    "theme" => theme = ThemeMode::parse(v),
                    "lang" => locale = Locale::parse(v),
                    _ => {}
                }
            }
        }
        (theme, locale)
    }

    fn encode_ini(self) -> String {
        format!(
            "theme={}\nlang={}\n",
            self.theme.as_str(),
            self.locale.code()
        )
    }

    fn save(self) {
        if let Some(p) = Self::path() {
            if let Some(parent) = p.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&p, self.encode_ini());
        }
    }
}

/// Analytical spring physics channels for event-driven 60 Hz UI motion.
struct GuiMotion {
    nav_pill_y: Spring1D,
    welcome_slide: Spring1D,
    ruler_q_hat: Spring1D,
    hover_blend: Spring1D,
}

impl GuiMotion {
    fn new(initial_view: GuiView, initial_q_hat: f64) -> Self {
        Self {
            nav_pill_y: Spring1D::settled(initial_view.nav_pill_y(), SpringConfig::SNAPPY),
            welcome_slide: Spring1D::settled(0.0, SpringConfig::CALM),
            ruler_q_hat: Spring1D::settled(initial_q_hat, SpringConfig::CALM),
            hover_blend: Spring1D::settled(0.0, SpringConfig::HOVER),
        }
    }

    fn is_active(&self) -> bool {
        !self.nav_pill_y.is_settled()
            || !self.welcome_slide.is_settled()
            || !self.ruler_q_hat.is_settled()
            || !self.hover_blend.is_settled()
    }

    fn step(&mut self, dt_secs: f64) -> bool {
        let a = self.nav_pill_y.advance(dt_secs);
        let b = self.welcome_slide.advance(dt_secs);
        let c = self.ruler_q_hat.advance(dt_secs);
        let d = self.hover_blend.advance(dt_secs);
        a || b || c || d
    }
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
    ui_rss_bytes: u64,
    ui_handles: u32,
    ui_gdi_objects: u32,
    active_view: GuiView,
    sort_by: GuiSort,
    proc_scroll: usize,
    overlay: GuiOverlay,
    show_all_rows: bool,
    paused: bool,
    prefs: UiPrefs,
    hovered_target: Option<HitTarget>,
    cursor_pos: Option<(i32, i32)>,
    motion: GuiMotion,
    toast: String,
    theme_dirty: bool,
}

fn onboarding_marker_path() -> Option<PathBuf> {
    std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|s| !s.trim().is_empty())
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
        let overlay = if should_show_welcome(opts) {
            GuiOverlay::Welcome(WelcomeStage::Intro)
        } else {
            GuiOverlay::None
        };
        let prefs = UiPrefs::load_with_overrides(opts.theme_override, opts.lang_override);

        if !opts.standalone && opts.config.is_none() && probe_service_pipe(&opts.pipe) {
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
                return Ok(Self {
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
                    ui_rss_bytes,
                    ui_handles,
                    ui_gdi_objects,
                    active_view: opts.initial_view,
                    sort_by: GuiSort::Cpu,
                    proc_scroll: 0,
                    overlay,
                    show_all_rows: false,
                    paused: false,
                    prefs,
                    hovered_target: None,
                    cursor_pos: None,
                    motion: GuiMotion::new(opts.initial_view, q0),
                    toast: String::new(),
                    theme_dirty: true,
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
        let q0 = snapshot
            .sample
            .conformal_latency
            .map(|c| c.conformal_upper_ms)
            .unwrap_or(0.0);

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
            overlay,
            show_all_rows: false,
            paused: false,
            prefs,
            hovered_target: None,
            cursor_pos: None,
            motion: GuiMotion::new(opts.initial_view, q0),
            toast: String::new(),
            theme_dirty: true,
        })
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
                        || st.dry_run != *dry_run;
                    *topology = st.topology;
                    *dry_run = st.dry_run;
                    *last_tick_count = st.tick_count;
                    *history = st.history;
                    *decisions = st.decisions;
                    *connected = true;
                    self.active_restraints = st.active_restraints;
                    self.enforced_restraints = st.enforced_restraints;
                    self.snapshot = st.snapshot;
                    is_new
                }
                Err(err) => {
                    *connected = false;
                    self.toast = format!("{}: {err}", strings(self.prefs.locale).conn_disconnected);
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
                    self.snapshot = snap;
                    true
                } else {
                    false
                }
            }
        };

        if let Some(c) = self.snapshot.sample.conformal_latency {
            if self.active_view == GuiView::Diagnostics {
                self.motion.ruler_q_hat.set_target(c.conformal_upper_ms);
            } else {
                self.motion.ruler_q_hat.snap(c.conformal_upper_ms);
            }
        }
        changed
    }

    fn select_view(&mut self, v: GuiView) {
        self.active_view = v;
        self.motion.nav_pill_y.set_target(v.nav_pill_y());
        self.toast.clear();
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
    }

    fn toggle_mode(&mut self) {
        let next_dry = !self.is_dry_run();
        let t = strings(self.prefs.locale);
        match &mut self.backend {
            GuiBackend::ServiceClient { pipe, dry_run, .. } => {
                match request_set_dry_run(pipe, next_dry) {
                    Ok(()) => {
                        *dry_run = next_dry;
                        self.toast = if next_dry {
                            t.toast_protection_paused.into()
                        } else {
                            t.toast_protection_enabled.into()
                        };
                    }
                    Err(e) => self.toast = e.to_string(),
                }
            }
            GuiBackend::Standalone { runtime, .. } => {
                runtime.set_dry_run(next_dry);
                self.toast = if next_dry {
                    t.toast_protection_paused.into()
                } else {
                    t.toast_protection_enabled.into()
                };
            }
        }
    }

    fn restore_all(&mut self) {
        let t = strings(self.prefs.locale);
        match &mut self.backend {
            GuiBackend::ServiceClient { pipe, .. } => match request_restore_all(pipe) {
                Ok(()) => self.toast = t.toast_restored_defaults.into(),
                Err(e) => self.toast = e.to_string(),
            },
            GuiBackend::Standalone { runtime, .. } => {
                let _ = runtime.restore_all(unix_now_ms());
                self.active_restraints = runtime.active_restraint_count();
                self.enforced_restraints = runtime.enforced_restraint_count();
                self.toast = t.toast_restored_defaults.into();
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
            return false;
        };
        match hit.target {
            HitTarget::SelectView(v) => self.select_view(v),
            HitTarget::ToggleMode => self.toggle_mode(),
            HitTarget::RestoreAll => self.restore_all(),
            HitTarget::ToggleTheme => self.toggle_theme(),
            HitTarget::ToggleLocale => self.toggle_locale(),
            HitTarget::TogglePause => {
                self.paused = !self.paused;
                self.toast = if self.paused {
                    strings(self.prefs.locale).toast_sampling_paused.into()
                } else {
                    String::new()
                };
            }
            HitTarget::OpenWelcome => {
                self.overlay = GuiOverlay::Welcome(WelcomeStage::Intro);
                self.motion.welcome_slide.snap(0.0);
            }
            HitTarget::SortBy(sort) => {
                self.sort_by = sort;
                self.proc_scroll = 0;
            }
            HitTarget::SelectProcessRow(idx) => {
                if let Some(p) = self.sorted_processes().get(idx) {
                    let pid = p.identity.pid;
                    self.overlay = if self.overlay.inspected_pid() == Some(pid) {
                        GuiOverlay::None
                    } else {
                        GuiOverlay::Inspector(pid)
                    };
                }
            }
            HitTarget::CloseInspector => self.overlay = GuiOverlay::None,
            HitTarget::ToggleShowMore => self.show_all_rows = !self.show_all_rows,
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

/// Runs the lightweight native Win32 desktop console (`wtm gui`).
pub fn run_gui(opts: GuiOptions) -> Result<(), Box<dyn std::error::Error>> {
    let mut app = GuiApp::new(&opts)?;
    let visible = opts.headless_ticks == 0 && opts.screenshot.is_none();
    let mut win = NativeWindow::create("TaskGov", 1240, 790, false)?;
    let pal0 = app.palette();
    win.set_theme_chrome(pal0.is_dark, pal0.bg_canvas);
    app.theme_dirty = false;
    let tick_rate = Duration::from_millis(opts.interval_ms.max(100));

    if visible {
        win.show();
    }
    let _ = win.poll_events();
    let (w0, h0) = win.client_size();
    let (ops0, mut hits) = app.build_frame(w0, h0);
    win.render_ops(&ops0)?;

    if opts.headless_ticks > 0 || opts.screenshot.is_some() {
        let ticks = opts
            .headless_ticks
            .max(if opts.screenshot.is_some() { 3 } else { 0 });
        let gdi_start = current_gdi_object_count();
        for _ in 0..ticks {
            std::thread::sleep(tick_rate);
            let _ = win.poll_events();
            let _ = app.refresh();
            // Snap springs cleanly during deterministic headless/screenshot ticks.
            app.motion.step(2.0);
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
            "GUI_HEADLESS_OK mode={} theme={} lang={} ticks={} procs={} ui_rss_mib={:.2} ui_handles={} gdi_start={} gdi_end={}",
            if app.is_service_client() {
                "service_ipc"
            } else {
                "standalone"
            },
            app.prefs.theme.as_str(),
            app.prefs.locale.code(),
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
    let mut last_frame = Instant::now();
    loop {
        let mut should_redraw = false;
        for ev in win.poll_events() {
            match ev {
                GuiEvent::CloseRequested | GuiEvent::KeyChar('q') => return Ok(()),
                GuiEvent::Escape => match app.overlay {
                    GuiOverlay::Welcome(_) => {
                        mark_onboarding_complete();
                        app.overlay = GuiOverlay::None;
                        should_redraw = true;
                    }
                    GuiOverlay::Inspector(_) => {
                        app.overlay = GuiOverlay::None;
                        should_redraw = true;
                    }
                    GuiOverlay::None => return Ok(()),
                },
                GuiEvent::KeyChar('t') => {
                    app.toggle_theme();
                    should_redraw = true;
                }
                GuiEvent::KeyChar('l') => {
                    app.toggle_locale();
                    should_redraw = true;
                }
                GuiEvent::KeyChar('1') if !app.overlay.is_welcome() => {
                    app.select_view(GuiView::Processes);
                    should_redraw = true;
                }
                GuiEvent::KeyChar('2') if !app.overlay.is_welcome() => {
                    app.select_view(GuiView::Performance);
                    should_redraw = true;
                }
                GuiEvent::KeyChar('3') if !app.overlay.is_welcome() => {
                    app.select_view(GuiView::Activity);
                    should_redraw = true;
                }
                GuiEvent::KeyChar('4') if !app.overlay.is_welcome() => {
                    app.select_view(GuiView::Diagnostics);
                    should_redraw = true;
                }
                GuiEvent::KeyChar('e') if !app.overlay.is_welcome() => {
                    app.toggle_mode();
                    should_redraw = true;
                }
                GuiEvent::KeyChar('x') if !app.overlay.is_welcome() => {
                    app.restore_all();
                    should_redraw = true;
                }
                GuiEvent::KeyChar(' ') if !app.overlay.is_welcome() => {
                    app.paused = !app.paused;
                    should_redraw = true;
                }
                GuiEvent::Up if !app.overlay.is_welcome() => {
                    app.scroll_rows(-1);
                    should_redraw = true;
                }
                GuiEvent::Down if !app.overlay.is_welcome() => {
                    app.scroll_rows(1);
                    should_redraw = true;
                }
                GuiEvent::Wheel { delta } if delta != 0 && !app.overlay.is_welcome() => {
                    app.scroll_rows(if delta > 0 { -2 } else { 2 });
                    should_redraw = true;
                }
                GuiEvent::Up | GuiEvent::Down | GuiEvent::Wheel { .. } => {}
                GuiEvent::KeyChar('\n') => match app.overlay {
                    GuiOverlay::Welcome(WelcomeStage::Intro) => {
                        app.overlay = GuiOverlay::Welcome(WelcomeStage::Setup);
                        app.motion.welcome_slide.set_target(1.0);
                        should_redraw = true;
                    }
                    GuiOverlay::Welcome(WelcomeStage::Setup) => {
                        mark_onboarding_complete();
                        app.overlay = GuiOverlay::None;
                        should_redraw = true;
                    }
                    GuiOverlay::None if app.active_view == GuiView::Processes => {
                        if let Some(p) = app.sorted_processes().get(app.proc_scroll) {
                            app.overlay = GuiOverlay::Inspector(p.identity.pid);
                            should_redraw = true;
                        }
                    }
                    GuiOverlay::Inspector(_) => {
                        app.overlay = GuiOverlay::None;
                        should_redraw = true;
                    }
                    _ => {}
                },
                GuiEvent::Hover { x, y } => {
                    if app.handle_hover(x, y, &hits) {
                        should_redraw = true;
                    }
                    win.set_hand_cursor(app.hovered_target.is_some());
                }
                GuiEvent::HoverLeave => {
                    if app.cursor_pos.take().is_some() || app.hovered_target.take().is_some() {
                        app.motion.hover_blend.snap(0.0);
                        should_redraw = true;
                    }
                    win.set_hand_cursor(false);
                }
                GuiEvent::Click { x, y } => {
                    if app.handle_click(x, y, &hits) {
                        should_redraw = true;
                    }
                }
                GuiEvent::KeyChar('r') | GuiEvent::Repaint => {
                    if ev == GuiEvent::KeyChar('r') {
                        let _ = app.refresh();
                    }
                    should_redraw = true;
                }
                GuiEvent::KeyChar(_) => {}
            }
        }

        if app.theme_dirty {
            let pal = app.palette();
            win.set_theme_chrome(pal.is_dark, pal.bg_canvas);
            app.theme_dirty = false;
            should_redraw = true;
        }

        if !app.paused && last_tick.elapsed() >= tick_rate {
            if app.refresh() {
                should_redraw = true;
            }
            last_tick = Instant::now();
        }

        let dt = last_frame.elapsed().as_secs_f64().clamp(0.001, 0.1);
        last_frame = Instant::now();
        if app.motion.is_active() {
            app.motion.step(dt);
            should_redraw = true;
        }

        if should_redraw {
            let (w, h) = win.client_size();
            let (ops, next_hits) = app.build_frame(w, h);
            hits = next_hits;
            if let Some((mx, my)) = app.cursor_pos {
                let live_hover = hits
                    .iter()
                    .rev()
                    .find(|r| r.contains(mx, my))
                    .map(|r| r.target);
                app.hovered_target = live_hover;
                win.set_hand_cursor(live_hover.is_some());
            }
            win.render_ops(&ops)?;
        }

        // Event-driven sleep: 60 Hz strictly while springs are moving, quiet 33ms idle otherwise.
        let sleep_ms = if app.motion.is_active() { 16 } else { 33 };
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_prefs_ini_roundtrip() {
        let p = UiPrefs {
            theme: ThemeMode::Light,
            locale: Locale::Vi,
        };
        let encoded = p.encode_ini();
        let (t, l) = UiPrefs::parse_ini(&format!("\u{feff}{encoded}"));
        assert_eq!(t, Some(ThemeMode::Light));
        assert_eq!(l, Some(Locale::Vi));
    }
}
