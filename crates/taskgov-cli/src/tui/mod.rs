//! Interactive 4-tab live TUI dashboard (`wtm tui`) state & event loop.
//!
//! Presentation widgets live in [`render`] to maintain strict separation of concerns.

mod render;

use std::cmp::Reverse;
use std::io::{self, Stdout};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::widgets::TableState;
use ratatui::Terminal;
use taskgov_core::{
    HandleSummary, PortEntry, ProcessIdentity, ProcessSnapshot, SampleOptions, SystemCollector,
    SystemSnapshot,
};
use taskgov_policy::{wildcard_match_ci, DecisionOutcome, GovernorConfig, GovernorRuntime};
use taskgov_sys::{
    apply_verified_controls, trim_verified_working_set, EcoQosState, PriorityClass,
    ProcessControlPatch,
};

use crate::format::unix_now_ms;

/// Startup options for `wtm tui`.
#[derive(Debug, Clone)]
pub struct TuiOptions {
    pub config: Option<PathBuf>,
    pub enforce: bool,
    pub interval_ms: u64,
    pub no_gpu: bool,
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

/// RAII terminal cleanup guard so raw mode and alternate screen are always restored.
struct TerminalGuard {
    terminal: Option<Terminal<CrosstermBackend<Stdout>>>,
    alt_screen_entered: bool,
}

impl TerminalGuard {
    fn init() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut guard = Self {
            terminal: None,
            alt_screen_entered: false,
        };
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        guard.alt_screen_entered = true;
        let backend = CrosstermBackend::new(stdout);
        guard.terminal = Some(Terminal::new(backend)?);
        Ok(guard)
    }

    fn terminal_mut(&mut self) -> &mut Terminal<CrosstermBackend<Stdout>> {
        self.terminal.as_mut().expect("terminal initialized")
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        if let Some(term) = self.terminal.as_mut() {
            if self.alt_screen_entered {
                let _ = execute!(term.backend_mut(), LeaveAlternateScreen);
            }
            let _ = term.show_cursor();
        } else if self.alt_screen_entered {
            let _ = execute!(io::stdout(), LeaveAlternateScreen);
        }
    }
}

pub(super) struct TuiApp {
    pub(super) collector: SystemCollector,
    pub(super) runtime: GovernorRuntime,
    pub(super) sample_opts: SampleOptions,
    pub(super) snapshot: SystemSnapshot,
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
            collector,
            runtime,
            sample_opts,
            snapshot,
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
            status_toast: format!("TaskGov-RS v0.3 TUI ready | Mode: {mode_label}"),
            inspect_modal: None,
        };
        app.reconcile_selection_after_refresh();
        Ok(app)
    }

    fn refresh_tick(&mut self) {
        let opts = SampleOptions::governor_diagnostic(
            self.sample_opts.include_gpu,
            self.runtime.has_any_active_governance(),
        );
        if let Ok(snap) = self.collector.sample_with_options(opts) {
            let topo = self.collector.cpu_topology().clone();
            let summary = self.runtime.process_tick(&snap, &topo);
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
            self.reconcile_selection_after_refresh();
        }
        if self.active_tab == ActiveTab::Ports {
            self.refresh_ports();
        }
    }

    fn refresh_ports(&mut self) {
        match self.collector.snapshot_ports(&self.snapshot.processes) {
            Ok(p) => {
                self.ports = p;
                self.ports_error = None;
            }
            Err(e) => {
                self.ports_error = Some(e.to_string());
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

    fn reconcile_selection_after_refresh(&mut self) {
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

    fn selected_process(&self) -> Option<ProcessSnapshot> {
        let list = self.filtered_sorted_processes();
        if let Some(target_id) = self.selected_identity {
            if let Some(p) = list.iter().find(|p| p.identity == target_id) {
                return Some((*p).clone());
            }
        }
        let idx = self.proc_table_state.selected().unwrap_or(0);
        list.get(idx).map(|p| (*p).clone())
    }

    fn open_inspect_modal(&mut self) {
        let Some(p) = self.selected_process() else {
            return;
        };
        let pid = p.identity.pid;
        let image_path = taskgov_sys::query_process_image_path(pid);
        let handles = self.collector.inspect_process_handles(pid, 10).ok();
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

    fn is_denylisted(&self, name: &str) -> bool {
        self.runtime
            .config()
            .denylist
            .iter()
            .any(|pat| wildcard_match_ci(pat, name))
    }

    fn apply_manual_action(&mut self, action: char) {
        let Some(p) = self.selected_process() else {
            self.status_toast = "No process selected".into();
            return;
        };
        let pid = p.identity.pid;
        let ct = p.identity.creation_time_100ns;
        let name = p.name;

        if self.is_denylisted(&name) {
            self.status_toast = format!("REFUSED: `{name}` (PID {pid}) is in Safe Denylist");
            return;
        }

        let res = match action {
            'b' => apply_verified_controls(
                pid,
                ct,
                &ProcessControlPatch {
                    priority: Some(PriorityClass::BelowNormal),
                    ..Default::default()
                },
            )
            .map(|_| format!("PID {pid} ({name}): Priority -> BelowNormal")),
            'n' => apply_verified_controls(
                pid,
                ct,
                &ProcessControlPatch {
                    priority: Some(PriorityClass::Normal),
                    ..Default::default()
                },
            )
            .map(|_| format!("PID {pid} ({name}): Priority -> Normal")),
            'k' => {
                let pool = self.runtime.background_pool_ids().to_vec();
                if pool.is_empty() {
                    self.status_toast =
                        "No background CPU pool available on single-core host".into();
                    return;
                }
                apply_verified_controls(
                    pid,
                    ct,
                    &ProcessControlPatch {
                        cpu_sets: Some(&pool),
                        ..Default::default()
                    },
                )
                .map(|_| {
                    format!(
                        "PID {pid} ({name}): Placed onto BackgroundPool ({} logical cores)",
                        pool.len()
                    )
                })
            }
            'a' => apply_verified_controls(
                pid,
                ct,
                &ProcessControlPatch {
                    cpu_sets: Some(&[]),
                    ..Default::default()
                },
            )
            .map(|_| format!("PID {pid} ({name}): CPU Sets cleared (All cores)")),
            'o' => apply_verified_controls(
                pid,
                ct,
                &ProcessControlPatch {
                    eco_qos: Some(EcoQosState::Enabled),
                    ..Default::default()
                },
            )
            .map(|_| format!("PID {pid} ({name}): EcoQoS (Efficiency Mode) -> Enabled")),
            't' => trim_verified_working_set(pid, ct)
                .map(|_| format!("PID {pid} ({name}): Working set trimmed (Zero-TOCTOU)")),
            _ => return,
        };

        self.status_toast = match res {
            Ok(msg) => msg,
            Err(err) => format!("PID {pid} ({name}) failed: {err}"),
        };
    }

    fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> bool {
        if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            return true;
        }
        if self.inspect_modal.is_some() {
            if matches!(code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) {
                self.inspect_modal = None;
            }
            return false;
        }
        if self.filter_mode {
            match code {
                KeyCode::Esc => {
                    self.filter_mode = false;
                    self.filter_query.clear();
                    self.selected_identity = None;
                    self.proc_table_state.select(Some(0));
                    self.reconcile_selection_after_refresh();
                }
                KeyCode::Enter => {
                    self.filter_mode = false;
                    self.reconcile_selection_after_refresh();
                }
                KeyCode::Backspace => {
                    self.filter_query.pop();
                    self.selected_identity = None;
                    self.proc_table_state.select(Some(0));
                    self.reconcile_selection_after_refresh();
                }
                KeyCode::Char(c) => {
                    self.filter_query.push(c);
                    self.selected_identity = None;
                    self.proc_table_state.select(Some(0));
                    self.reconcile_selection_after_refresh();
                }
                _ => {}
            }
            return false;
        }

        match code {
            KeyCode::Char('q') => return true,
            KeyCode::Tab => {
                self.active_tab = self.active_tab.next();
                if self.active_tab == ActiveTab::Ports {
                    self.refresh_ports();
                }
            }
            KeyCode::BackTab => {
                self.active_tab = self.active_tab.prev();
                if self.active_tab == ActiveTab::Ports {
                    self.refresh_ports();
                }
            }
            KeyCode::Char('1') => self.active_tab = ActiveTab::Processes,
            KeyCode::Char('2') => self.active_tab = ActiveTab::TreeGroups,
            KeyCode::Char('3') => {
                self.active_tab = ActiveTab::Ports;
                self.refresh_ports();
            }
            KeyCode::Char('4') => self.active_tab = ActiveTab::Governor,
            KeyCode::Char('e') => {
                let next_dry = !self.runtime.config().dry_run;
                self.runtime.set_dry_run(next_dry);
                self.status_toast = if next_dry {
                    "Governor switched to safe DRY-RUN mode".into()
                } else {
                    "Governor switched to ACTIVE ENFORCE mode".into()
                };
            }
            KeyCode::Char('x') => {
                let restored = self.runtime.restore_all(unix_now_ms());
                let applied = restored
                    .iter()
                    .filter(|d| d.outcome == DecisionOutcome::Applied)
                    .count();
                self.active_restraints = self.runtime.active_restraint_count();
                self.enforced_restraints = self.runtime.enforced_restraint_count();
                self.status_toast = format!(
                    "RestoreAll: {applied}/{} adjustment(s) applied cleanly ({} remaining)",
                    restored.len(),
                    self.enforced_restraints
                );
            }
            KeyCode::Char('r') => {
                self.refresh_tick();
                self.status_toast = "Manual telemetry refresh complete".into();
            }
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') if self.active_tab != ActiveTab::Processes => {
                self.move_selection(-1);
            }
            KeyCode::Up => self.move_selection(-1),
            KeyCode::PageDown => self.move_selection(10),
            KeyCode::PageUp => self.move_selection(-10),
            KeyCode::Char('/') if self.active_tab == ActiveTab::Processes => {
                self.filter_mode = true;
            }
            KeyCode::Char('c') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Cpu;
                self.reconcile_selection_after_refresh();
                self.status_toast = "Sorted processes by CPU%".into();
            }
            KeyCode::Char('m') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Mem;
                self.reconcile_selection_after_refresh();
                self.status_toast = "Sorted processes by Memory (RSS)".into();
            }
            KeyCode::Char('h') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Handles;
                self.reconcile_selection_after_refresh();
                self.status_toast = "Sorted processes by Handle count".into();
            }
            KeyCode::Char('p') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Pid;
                self.reconcile_selection_after_refresh();
                self.status_toast = "Sorted processes by PID".into();
            }
            KeyCode::Enter if self.active_tab == ActiveTab::Processes => {
                self.open_inspect_modal();
            }
            KeyCode::Char(c @ ('b' | 'n' | 'k' | 'a' | 'o' | 't'))
                if self.active_tab == ActiveTab::Processes =>
            {
                self.apply_manual_action(c);
            }
            KeyCode::Char('g') if self.active_tab == ActiveTab::TreeGroups => {
                self.show_app_groups = !self.show_app_groups;
                self.tree_scroll = 0;
            }
            KeyCode::Char('l') if self.active_tab == ActiveTab::Ports => {
                self.ports_listening_only = !self.ports_listening_only;
                self.port_scroll = 0;
            }
            _ => {}
        }
        false
    }

    fn move_selection(&mut self, delta: isize) {
        match self.active_tab {
            ActiveTab::Processes => {
                let list = self.filtered_sorted_processes();
                let len = list.len();
                if len == 0 {
                    self.proc_table_state.select(None);
                    self.selected_identity = None;
                    return;
                }
                let cur = self.proc_table_state.selected().unwrap_or(0) as isize;
                let next = (cur + delta).clamp(0, len.saturating_sub(1) as isize) as usize;
                let picked_id = list[next].identity;
                self.proc_table_state.select(Some(next));
                self.selected_identity = Some(picked_id);
            }
            ActiveTab::TreeGroups => {
                self.tree_scroll = self.tree_scroll.saturating_add_signed(delta);
            }
            ActiveTab::Ports => {
                self.port_scroll = self.port_scroll.saturating_add_signed(delta);
            }
            ActiveTab::Governor => {
                self.gov_scroll = self.gov_scroll.saturating_add_signed(delta);
            }
        }
    }
}

impl Drop for TuiApp {
    fn drop(&mut self) {
        if self.runtime.has_any_enforced_os_state() {
            let restored = self.runtime.restore_all(unix_now_ms());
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

/// Runs the interactive `ratatui` TUI event loop (with RAII OS restoration on exit or error).
pub fn run_tui(opts: TuiOptions) -> Result<(), Box<dyn std::error::Error>> {
    let mut app = TuiApp::new(&opts)?;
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
    if app.runtime.has_any_enforced_os_state() {
        let restored = app.runtime.restore_all(unix_now_ms());
        for d in restored {
            if !matches!(
                d.outcome,
                DecisionOutcome::Applied
                    | DecisionOutcome::DryRunLogged
                    | DecisionOutcome::IdentityMismatchSkipped
            ) {
                eprintln!(
                    "[taskgov-tui] exit restore failed for {}: {:?}",
                    d.process_name, d.outcome
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};
    use taskgov_core::ProcessIdentity;

    #[test]
    fn b9_sort_and_filter_keep_highlighted_row_locked_to_selected_identity() {
        let mut app = TuiApp::new(&TuiOptions {
            config: None,
            enforce: false,
            interval_ms: 1000,
            no_gpu: true,
        })
        .expect("init TuiApp");

        // Replace snapshot processes with two deterministic entries whose order flips under Cpu vs Mem sort.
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

        // Sort by Memory: beta_mem moves to row 0, alpha_cpu moves to row 1.
        // Highlighted row MUST follow alpha_cpu (row 1) so render and manual actions NEVER diverge!
        app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
        let list = app.filtered_sorted_processes();
        let row = app.proc_table_state.selected().expect("selected row");
        assert_eq!(list[row].identity, id_a);
        assert_eq!(
            app.selected_process().expect("selected proc").identity,
            id_a
        );

        // Filter to "beta": alpha_cpu disappears -> highlight & selected_identity MUST both switch to id_b!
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
}
