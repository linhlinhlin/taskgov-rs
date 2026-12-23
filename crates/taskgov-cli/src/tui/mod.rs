//! Interactive 4-tab live TUI dashboard (`wtm tui`) state & event loop.
//!
//! Auto-attaches to a running `wtm service` daemon over local Named Pipe IPC (`ServiceClient` mode)
//! so `UI + Service` never duplicate kernel polling or conflict in Enforce mode; falls back cleanly
//! to `Standalone` mode when no service is running or `--standalone` is passed.

mod input;
mod render;
mod render_cards;

use std::cmp::Reverse;
use std::io::{self, Stdout};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::widgets::TableState;
use ratatui::Terminal;
use taskgov_core::{
    CpuTopologySnapshot, HandleSummary, PortEntry, ProcessIdentity, ProcessSnapshot, SampleOptions,
    SystemCollector, SystemSnapshot, SystemTelemetrySample,
};
use taskgov_policy::{
    wildcard_match_ci, DecisionOutcome, GovernorConfig, GovernorDecision, GovernorRuntime,
};
use taskgov_sys::query_self_metrics;

use crate::format::unix_now_ms;
use crate::service_ipc::{
    fetch_inspect_handles, fetch_ports, fetch_tui_state, probe_service_pipe, request_set_dry_run,
};

/// Startup options for `wtm tui`.
#[derive(Debug, Clone)]
pub struct TuiOptions {
    pub config: Option<PathBuf>,
    pub enforce: bool,
    pub interval_ms: u64,
    pub no_gpu: bool,
    pub pipe: String,
    pub standalone: bool,
    pub headless_ticks: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActiveTab {
    Processes,
    TreeGroups,
    Ports,
    Governor,
}

impl ActiveTab {
    pub(super) const fn index(self) -> usize {
        match self {
            Self::Processes => 0,
            Self::TreeGroups => 1,
            Self::Ports => 2,
            Self::Governor => 3,
        }
    }

    pub(super) const fn next(self) -> Self {
        match self {
            Self::Processes => Self::TreeGroups,
            Self::TreeGroups => Self::Ports,
            Self::Ports => Self::Governor,
            Self::Governor => Self::Processes,
        }
    }

    pub(super) const fn prev(self) -> Self {
        match self {
            Self::Processes => Self::Governor,
            Self::TreeGroups => Self::Processes,
            Self::Ports => Self::TreeGroups,
            Self::Governor => Self::Ports,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TuiSort {
    Cpu,
    Mem,
    Handles,
    Pid,
}

impl TuiSort {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU%",
            Self::Mem => "RSS",
            Self::Handles => "HANDLES",
            Self::Pid => "PID",
        }
    }
}

pub(super) struct InspectModal {
    pub(super) pid: u32,
    pub(super) name: String,
    pub(super) image_path: Option<String>,
    pub(super) handles: Option<HandleSummary>,
    pub(super) rss_bytes: u64,
    pub(super) cpu_percent: f32,
    pub(super) threads: u32,
    pub(super) handle_count: u32,
}

pub(super) enum TuiBackend {
    ServiceClient {
        pipe: String,
        topology: CpuTopologySnapshot,
        config: Box<GovernorConfig>,
        dry_run: bool,
        history: Vec<SystemTelemetrySample>,
        decisions: Vec<GovernorDecision>,
        decision_capacity: usize,
        connected: bool,
        tick_count: u64,
    },
    Standalone {
        collector: Box<SystemCollector>,
        runtime: Box<GovernorRuntime>,
        sample_opts: SampleOptions,
    },
}

/// RAII terminal cleanup guard so raw mode and alternate screen are always restored.
struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

struct RawInitRollback {
    alt_screen_entered: bool,
    armed: bool,
}

impl Drop for RawInitRollback {
    fn drop(&mut self) {
        if self.armed {
            let _ = disable_raw_mode();
            if self.alt_screen_entered {
                let _ = execute!(io::stdout(), LeaveAlternateScreen);
            }
        }
    }
}

impl TerminalGuard {
    fn init() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut rollback = RawInitRollback {
            alt_screen_entered: false,
            armed: true,
        };
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        rollback.alt_screen_entered = true;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        rollback.armed = false;
        Ok(Self { terminal })
    }

    fn terminal_mut(&mut self) -> &mut Terminal<CrosstermBackend<Stdout>> {
        &mut self.terminal
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

pub(super) struct TuiApp {
    pub(super) backend: TuiBackend,
    pub(super) snapshot: SystemSnapshot,
    pub(super) ui_rss_bytes: u64,
    pub(super) ui_handle_count: u32,
    pub(super) ports: Vec<PortEntry>,
    pub(super) ports_error: Option<String>,
    pub(super) ports_listening_only: bool,
    pub(super) active_tab: ActiveTab,
    pub(super) sort_by: TuiSort,
    pub(super) show_app_groups: bool,
    pub(super) filter_mode: bool,
    pub(super) filter_query: String,
    pub(super) proc_table_state: TableState,
    pub(super) selected_identity: Option<ProcessIdentity>,
    pub(super) tree_scroll: usize,
    pub(super) port_scroll: usize,
    pub(super) gov_scroll: usize,
    pub(super) active_restraints: usize,
    pub(super) enforced_restraints: usize,
    pub(super) status_toast: String,
    pub(super) inspect_modal: Option<InspectModal>,
}

impl TuiApp {
    fn new(opts: &TuiOptions) -> Result<Self, Box<dyn std::error::Error>> {
        let self_m = query_self_metrics().ok();
        let ui_rss_bytes = self_m.map(|m| m.working_set_bytes).unwrap_or(0);
        let ui_handle_count = self_m.map(|m| m.handle_count).unwrap_or(0);

        if !opts.standalone && opts.config.is_none() && probe_service_pipe(&opts.pipe) {
            if let Ok(mut st) = fetch_tui_state(&opts.pipe) {
                if opts.enforce && st.dry_run && request_set_dry_run(&opts.pipe, false).is_ok() {
                    st.dry_run = false;
                    st.config.dry_run = false;
                }
                let mut proc_table_state = TableState::default();
                proc_table_state.select(Some(0));
                let mode_label = if st.dry_run {
                    "DRY-RUN (press 'e' to toggle ENFORCE on Service)"
                } else {
                    "ENFORCE ACTIVE on Service (press 'e' to switch to DRY-RUN)"
                };
                let mut app = Self {
                    backend: TuiBackend::ServiceClient {
                        pipe: opts.pipe.clone(),
                        topology: st.topology,
                        config: Box::new(st.config),
                        dry_run: st.dry_run,
                        history: st.history,
                        decisions: st.decisions,
                        decision_capacity: st.decision_capacity,
                        connected: true,
                        tick_count: st.tick_count,
                    },
                    snapshot: st.snapshot,
                    ui_rss_bytes,
                    ui_handle_count,
                    ports: Vec::new(),
                    ports_error: None,
                    ports_listening_only: true,
                    active_tab: ActiveTab::Processes,
                    sort_by: TuiSort::Cpu,
                    show_app_groups: false,
                    filter_mode: false,
                    filter_query: String::new(),
                    proc_table_state,
                    selected_identity: None,
                    tree_scroll: 0,
                    port_scroll: 0,
                    gov_scroll: 0,
                    active_restraints: st.active_restraints,
                    enforced_restraints: st.enforced_restraints,
                    status_toast: format!(
                        "Attached to Service IPC `{}` (thin client) | Mode: {mode_label}",
                        opts.pipe
                    ),
                    inspect_modal: None,
                };
                app.reconcile_selection_after_refresh();
                return Ok(app);
            }
        }

        let mut cfg = match &opts.config {
            Some(path) => GovernorConfig::load_from_file(path)?,
            None => GovernorConfig::default_recommended(),
        };
        if opts.enforce {
            cfg.dry_run = false;
        }

        let mut collector = SystemCollector::new(120)?;
        collector.set_conformal_budget_ms(cfg.probalance.latency_budget_ms);
        let topo = collector.cpu_topology().clone();
        let runtime = GovernorRuntime::new(cfg, &topo, 200);
        let sample_opts = SampleOptions::governor_diagnostic(!opts.no_gpu, false);

        let _ = collector.sample_with_options(sample_opts)?;
        std::thread::sleep(Duration::from_millis(120));
        let snapshot = collector.sample_with_options(sample_opts)?;

        let mut proc_table_state = TableState::default();
        proc_table_state.select(Some(0));

        let mode_label = if runtime.config().dry_run {
            "DRY-RUN (press 'e' to toggle ENFORCE)"
        } else {
            "ENFORCE ACTIVE (press 'e' to switch to DRY-RUN)"
        };

        let mut app = Self {
            backend: TuiBackend::Standalone {
                collector: Box::new(collector),
                runtime: Box::new(runtime),
                sample_opts,
            },
            snapshot,
            ui_rss_bytes,
            ui_handle_count,
            ports: Vec::new(),
            ports_error: None,
            ports_listening_only: true,
            active_tab: ActiveTab::Processes,
            sort_by: TuiSort::Cpu,
            show_app_groups: false,
            filter_mode: false,
            filter_query: String::new(),
            proc_table_state,
            selected_identity: None,
            tree_scroll: 0,
            port_scroll: 0,
            gov_scroll: 0,
            active_restraints: 0,
            enforced_restraints: 0,
            status_toast: format!("TaskGov-RS v0.3 Standalone TUI ready | Mode: {mode_label}"),
            inspect_modal: None,
        };
        app.reconcile_selection_after_refresh();
        Ok(app)
    }

    pub(super) fn is_service_client(&self) -> bool {
        matches!(self.backend, TuiBackend::ServiceClient { .. })
    }

    pub(super) fn is_service_connected(&self) -> bool {
        match &self.backend {
            TuiBackend::ServiceClient { connected, .. } => *connected,
            TuiBackend::Standalone { .. } => false,
        }
    }

    pub(super) fn topology(&self) -> &CpuTopologySnapshot {
        match &self.backend {
            TuiBackend::ServiceClient { topology, .. } => topology,
            TuiBackend::Standalone { collector, .. } => collector.cpu_topology(),
        }
    }

    pub(super) fn governor_config(&self) -> &GovernorConfig {
        match &self.backend {
            TuiBackend::ServiceClient { config, .. } => config,
            TuiBackend::Standalone { runtime, .. } => runtime.config(),
        }
    }

    pub(super) fn is_dry_run(&self) -> bool {
        match &self.backend {
            TuiBackend::ServiceClient { dry_run, .. } => *dry_run,
            TuiBackend::Standalone { runtime, .. } => runtime.config().dry_run,
        }
    }

    pub(super) fn background_pool_ids(&self) -> &[u32] {
        match &self.backend {
            TuiBackend::ServiceClient { topology, .. } => &topology.partition.background_pool_ids,
            TuiBackend::Standalone { runtime, .. } => runtime.background_pool_ids(),
        }
    }

    pub(super) fn history_samples(&self) -> Vec<SystemTelemetrySample> {
        match &self.backend {
            TuiBackend::ServiceClient { history, .. } => history.clone(),
            TuiBackend::Standalone { collector, .. } => {
                collector.history().iter().copied().collect()
            }
        }
    }

    pub(super) fn decision_log_newest_first(&self) -> Vec<GovernorDecision> {
        match &self.backend {
            TuiBackend::ServiceClient { decisions, .. } => decisions.clone(),
            TuiBackend::Standalone { runtime, .. } => {
                let mut entries: Vec<GovernorDecision> =
                    runtime.decision_log().iter().cloned().collect();
                entries.reverse();
                entries
            }
        }
    }

    pub(super) fn decision_capacity(&self) -> usize {
        match &self.backend {
            TuiBackend::ServiceClient {
                decision_capacity, ..
            } => *decision_capacity,
            TuiBackend::Standalone { runtime, .. } => runtime.decision_log().capacity(),
        }
    }

    pub(super) fn refresh_tick(&mut self) {
        if let Ok(m) = query_self_metrics() {
            self.ui_rss_bytes = m.working_set_bytes;
            self.ui_handle_count = m.handle_count;
        }

        let mut updated = false;
        match &mut self.backend {
            TuiBackend::ServiceClient {
                pipe,
                topology,
                config,
                dry_run,
                history,
                decisions,
                decision_capacity,
                connected,
                tick_count,
            } => match fetch_tui_state(pipe) {
                Ok(st) => {
                    *topology = st.topology;
                    **config = st.config;
                    *dry_run = st.dry_run;
                    *history = st.history;
                    *decisions = st.decisions;
                    *decision_capacity = st.decision_capacity;
                    *connected = true;
                    *tick_count = st.tick_count;
                    self.active_restraints = st.active_restraints;
                    self.enforced_restraints = st.enforced_restraints;
                    self.snapshot = st.snapshot;
                    updated = true;
                }
                Err(err) => {
                    *connected = false;
                    self.status_toast = format!("Service IPC unreachable ({err}) — retrying...");
                }
            },
            TuiBackend::Standalone {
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
                    let summary = runtime.process_tick(&snap, &topo);
                    self.active_restraints = summary.active_restraints;
                    self.enforced_restraints = summary.enforced_restraints;
                    if let Some(last) = summary.decisions.last() {
                        self.status_toast = format!(
                            "Governor: {} ({}) -> {:?}",
                            last.process_name,
                            last.pid
                                .map(|p| p.to_string())
                                .unwrap_or_else(|| "SYS".into()),
                            last.outcome
                        );
                    }
                    self.snapshot = snap;
                    updated = true;
                }
            }
        }
        if updated {
            self.reconcile_selection_after_refresh();
        }
        if self.active_tab == ActiveTab::Ports {
            self.refresh_ports();
        }
    }

    pub(super) fn refresh_ports(&mut self) {
        match &self.backend {
            TuiBackend::ServiceClient { pipe, .. } => match fetch_ports(pipe) {
                Ok(p) => {
                    self.ports = p;
                    self.ports_error = None;
                }
                Err(e) => {
                    self.ports_error = Some(e);
                }
            },
            TuiBackend::Standalone { collector, .. } => {
                match collector.snapshot_ports(&self.snapshot.processes) {
                    Ok(p) => {
                        self.ports = p;
                        self.ports_error = None;
                    }
                    Err(e) => {
                        self.ports_error = Some(e.to_string());
                    }
                }
            }
        }
    }

    pub(super) fn filtered_sorted_processes(&self) -> Vec<&ProcessSnapshot> {
        let q = self.filter_query.trim().to_ascii_lowercase();
        let mut list: Vec<&ProcessSnapshot> = self
            .snapshot
            .processes
            .iter()
            .filter(|p| {
                q.is_empty()
                    || p.name.to_ascii_lowercase().contains(&q)
                    || p.identity.pid.to_string().contains(&q)
            })
            .collect();

        match self.sort_by {
            TuiSort::Cpu => list.sort_by(|a, b| {
                b.cpu_percent
                    .total_cmp(&a.cpu_percent)
                    .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
            }),
            TuiSort::Mem => list.sort_by_key(|p| Reverse(p.working_set_bytes)),
            TuiSort::Handles => list.sort_by_key(|p| Reverse(p.handle_count)),
            TuiSort::Pid => list.sort_by_key(|p| p.identity.pid),
        }
        list
    }

    pub(super) fn reconcile_selection_after_refresh(&mut self) {
        let list = self.filtered_sorted_processes();
        if list.is_empty() {
            self.proc_table_state.select(None);
            self.selected_identity = None;
            return;
        }
        if let Some(target_id) = self.selected_identity {
            if let Some(new_idx) = list.iter().position(|p| p.identity == target_id) {
                self.proc_table_state.select(Some(new_idx));
                return;
            }
        }
        let clamped = self
            .proc_table_state
            .selected()
            .unwrap_or(0)
            .min(list.len() - 1);
        let picked_id = list[clamped].identity;
        self.proc_table_state.select(Some(clamped));
        self.selected_identity = Some(picked_id);
    }

    pub(super) fn selected_process(&self) -> Option<ProcessSnapshot> {
        let list = self.filtered_sorted_processes();
        if let Some(target_id) = self.selected_identity {
            if let Some(p) = list.iter().find(|p| p.identity == target_id) {
                return Some((*p).clone());
            }
        }
        let idx = self.proc_table_state.selected().unwrap_or(0);
        list.get(idx).map(|p| (*p).clone())
    }

    pub(super) fn open_inspect_modal(&mut self) {
        let Some(p) = self.selected_process() else {
            return;
        };
        let pid = p.identity.pid;
        let image_path = taskgov_sys::query_process_image_path(pid);
        let handles = match &mut self.backend {
            TuiBackend::ServiceClient { pipe, .. } => fetch_inspect_handles(pipe, pid).ok(),
            TuiBackend::Standalone { collector, .. } => {
                collector.inspect_process_handles(pid, 10).ok()
            }
        };
        self.inspect_modal = Some(InspectModal {
            pid,
            name: p.name,
            image_path,
            handles,
            rss_bytes: p.working_set_bytes,
            cpu_percent: p.cpu_percent,
            threads: p.thread_count,
            handle_count: p.handle_count,
        });
    }

    pub(super) fn is_denylisted(&self, name: &str) -> bool {
        self.governor_config()
            .denylist
            .iter()
            .any(|pat| wildcard_match_ci(pat, name))
    }
}

impl Drop for TuiApp {
    fn drop(&mut self) {
        if let TuiBackend::Standalone { runtime, .. } = &mut self.backend {
            if runtime.has_any_enforced_os_state() {
                let restored = runtime.restore_all(unix_now_ms());
                for d in restored {
                    if !matches!(
                        d.outcome,
                        DecisionOutcome::Applied
                            | DecisionOutcome::DryRunLogged
                            | DecisionOutcome::IdentityMismatchSkipped
                    ) {
                        eprintln!(
                            "[taskgov-tui] shutdown restore failed for {}: {:?}",
                            d.process_name, d.outcome
                        );
                    }
                }
            }
        }
    }
}

/// Runs the interactive `ratatui` TUI event loop (or bounded offscreen `TestBackend` ticks
/// when `opts.headless_ticks > 0` for automated `UI + Service` soak KPI measurement).
pub fn run_tui(opts: TuiOptions) -> Result<(), Box<dyn std::error::Error>> {
    let mut app = TuiApp::new(&opts)?;

    if opts.headless_ticks > 0 {
        let mut terminal = Terminal::new(TestBackend::new(160, 45))?;
        terminal.draw(|frame| app.render(frame))?;
        let tick_rate = Duration::from_millis(opts.interval_ms.max(100));
        for _ in 0..opts.headless_ticks {
            std::thread::sleep(tick_rate);
            app.refresh_tick();
            terminal.draw(|frame| app.render(frame))?;
        }
        println!(
            "TUI_HEADLESS_OK mode={} ticks={} procs={} ui_rss_mib={:.2} ui_handles={}",
            if app.is_service_client() {
                "service_ipc"
            } else {
                "standalone"
            },
            opts.headless_ticks,
            app.snapshot.processes.len(),
            app.ui_rss_bytes as f64 / (1024.0 * 1024.0),
            app.ui_handle_count
        );
        return Ok(());
    }

    let mut guard = TerminalGuard::init()?;

    let tick_rate = Duration::from_millis(opts.interval_ms.max(250));
    let mut last_tick = Instant::now();

    loop {
        guard.terminal_mut().draw(|frame| app.render(frame))?;

        let timeout = tick_rate.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press && app.handle_key(key.code, key.modifiers) {
                    break;
                }
            }
        }

        if last_tick.elapsed() >= tick_rate {
            app.refresh_tick();
            last_tick = Instant::now();
        }
    }

    drop(guard);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};
    use taskgov_core::ProcessIdentity;
    use taskgov_sys::DEFAULT_PIPE_NAME;

    #[test]
    fn b9_sort_and_filter_keep_highlighted_row_locked_to_selected_identity() {
        let mut app = TuiApp::new(&TuiOptions {
            config: None,
            enforce: false,
            interval_ms: 1000,
            no_gpu: true,
            pipe: DEFAULT_PIPE_NAME.to_string(),
            standalone: true,
            headless_ticks: 0,
        })
        .expect("init TuiApp");

        let id_a = ProcessIdentity {
            pid: 9001,
            creation_time_100ns: 100,
        };
        let id_b = ProcessIdentity {
            pid: 9002,
            creation_time_100ns: 200,
        };
        let mut proc_a = app.snapshot.processes[0].clone();
        proc_a.identity = id_a;
        proc_a.name = "alpha_cpu.exe".into();
        proc_a.cpu_percent = 90.0;
        proc_a.working_set_bytes = 10 * 1024 * 1024;

        let mut proc_b = proc_a.clone();
        proc_b.identity = id_b;
        proc_b.name = "beta_mem.exe".into();
        proc_b.cpu_percent = 5.0;
        proc_b.working_set_bytes = 500 * 1024 * 1024;

        app.snapshot.processes = vec![proc_a, proc_b];
        app.sort_by = TuiSort::Cpu;
        app.selected_identity = None;
        app.proc_table_state.select(Some(0));
        app.reconcile_selection_after_refresh();
        assert_eq!(app.selected_identity, Some(id_a));
        assert_eq!(app.proc_table_state.selected(), Some(0));

        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        let list = app.filtered_sorted_processes();
        let row = app.proc_table_state.selected().expect("selected row");
        assert_eq!(list[row].identity, id_a);
        assert_eq!(
            app.selected_process().expect("selected proc").identity,
            id_a
        );

        app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
        for ch in "beta".chars() {
            app.handle_key(KeyCode::Char(ch), KeyModifiers::NONE);
        }
        let filtered = app.filtered_sorted_processes();
        let frow = app.proc_table_state.selected().expect("filtered row");
        assert_eq!(filtered[frow].identity, id_b);
        assert_eq!(
            app.selected_process().expect("filtered proc").identity,
            id_b
        );
    }

    #[test]
    fn tui_renders_all_five_telemetry_dimension_sparklines() {
        let mut app = TuiApp::new(&TuiOptions {
            config: None,
            enforce: false,
            interval_ms: 1000,
            no_gpu: true,
            pipe: DEFAULT_PIPE_NAME.to_string(),
            standalone: true,
            headless_ticks: 0,
        })
        .expect("init TuiApp");
        let mut terminal = Terminal::new(TestBackend::new(160, 40)).expect("test backend");
        terminal
            .draw(|frame| app.render(frame))
            .expect("render 5-dim TUI frame");

        let buf = terminal.backend().buffer();
        let mut rendered = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                rendered.push_str(buf[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        for title in ["01 CPU", "02 RAM", "03 GPU", "04 DISK I/O", "05 NETWORK"] {
            assert!(
                rendered.contains(title),
                "expected 5-dim telemetry card `{title}` in TUI render"
            );
        }
    }
}
