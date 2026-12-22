//! Interactive 4-tab live TUI dashboard (`wtm tui`) built with `ratatui` + `crossterm`.
//!
//! Designed for minimal CPU (< 1%) and memory (< 35 MiB Peak RSS) overhead via reactive
//! event-driven rendering with a 1-second telemetry refresh cadence.

use std::io::{self, Stdout};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, Gauge, List, ListItem, Paragraph, Row, Sparkline, Table,
    TableState, Tabs, Wrap,
};
use ratatui::{Frame, Terminal};
use taskgov_core::{
    build_app_groups, build_process_tree, AppGroupSummary, HandleSummary, PortEntry,
    ProcessSnapshot, ProcessTreeNode, SampleOptions, SystemCollector, SystemSnapshot,
};
use taskgov_policy::{
    DecisionOutcome, GovernorAction, GovernorConfig, GovernorDecision, GovernorRuntime, RuleSource,
};
use taskgov_sys::{
    set_process_default_cpu_sets, set_process_eco_qos, set_process_priority,
    trim_process_working_set, EcoQosState, PriorityClass,
};

/// Startup options for `wtm tui`.
#[derive(Debug, Clone)]
pub struct TuiOptions {
    pub config: Option<PathBuf>,
    pub enforce: bool,
    pub interval_ms: u64,
    pub no_gpu: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Processes,
    TreeGroups,
    Ports,
    Governor,
}

impl ActiveTab {
    const fn index(self) -> usize {
        match self {
            Self::Processes => 0,
            Self::TreeGroups => 1,
            Self::Ports => 2,
            Self::Governor => 3,
        }
    }

    const fn next(self) -> Self {
        match self {
            Self::Processes => Self::TreeGroups,
            Self::TreeGroups => Self::Ports,
            Self::Ports => Self::Governor,
            Self::Governor => Self::Processes,
        }
    }

    const fn prev(self) -> Self {
        match self {
            Self::Processes => Self::Governor,
            Self::TreeGroups => Self::Processes,
            Self::Ports => Self::TreeGroups,
            Self::Governor => Self::Ports,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TuiSort {
    Cpu,
    Mem,
    Handles,
    Pid,
}

impl TuiSort {
    const fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU%",
            Self::Mem => "RSS",
            Self::Handles => "HANDLES",
            Self::Pid => "PID",
        }
    }
}

struct InspectModal {
    pid: u32,
    name: String,
    image_path: Option<String>,
    handles: Option<HandleSummary>,
    rss_bytes: u64,
    cpu_percent: f32,
    threads: u32,
    handle_count: u32,
}

/// RAII terminal cleanup guard so raw mode and alternate screen are always restored.
struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn init() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        Ok(Self { terminal })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

struct TuiApp {
    collector: SystemCollector,
    runtime: GovernorRuntime,
    sample_opts: SampleOptions,
    snapshot: SystemSnapshot,
    ports: Vec<PortEntry>,
    ports_error: Option<String>,
    ports_listening_only: bool,
    active_tab: ActiveTab,
    sort_by: TuiSort,
    show_app_groups: bool,
    filter_mode: bool,
    filter_query: String,
    proc_table_state: TableState,
    tree_scroll: usize,
    port_scroll: usize,
    gov_scroll: usize,
    active_restraints: usize,
    status_toast: String,
    inspect_modal: Option<InspectModal>,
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
        let topo = collector.cpu_topology().clone();
        let runtime = GovernorRuntime::new(cfg, &topo, 200);
        let sample_opts = SampleOptions::lightweight(!opts.no_gpu);

        // Warm-up + first real tick so CPU% and Net rates are populated immediately.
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

        Ok(Self {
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
            tree_scroll: 0,
            port_scroll: 0,
            gov_scroll: 0,
            active_restraints: 0,
            status_toast: format!("TaskGov-RS TUI ready | Mode: {mode_label}"),
            inspect_modal: None,
        })
    }

    fn refresh_tick(&mut self) {
        if let Ok(snap) = self.collector.sample_with_options(self.sample_opts) {
            let topo = self.collector.cpu_topology().clone();
            let summary = self.runtime.process_tick(&snap, &topo);
            self.active_restraints = summary.active_restraints;
            if let Some(last) = summary.decisions.last() {
                self.status_toast = format!(
                    "Governor: {} ({}) -> {:?}",
                    last.process_name,
                    last.pid.map(|p| p.to_string()).unwrap_or_else(|| "SYS".into()),
                    last.outcome
                );
            }
            self.snapshot = snap;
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

    fn filtered_sorted_processes(&self) -> Vec<&ProcessSnapshot> {
        let q = self.filter_query.trim().to_ascii_lowercase();
        let mut list: Vec<&ProcessSnapshot> = self
            .snapshot
            .processes
            .iter()
            .filter(|p| {
                if q.is_empty() {
                    true
                } else {
                    p.name.to_ascii_lowercase().contains(&q)
                        || p.identity.pid.to_string().contains(&q)
                }
            })
            .collect();

        match self.sort_by {
            TuiSort::Cpu => list.sort_by(|a, b| {
                b.cpu_percent
                    .total_cmp(&a.cpu_percent)
                    .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
            }),
            TuiSort::Mem => list.sort_by(|a, b| b.working_set_bytes.cmp(&a.working_set_bytes)),
            TuiSort::Handles => list.sort_by(|a, b| b.handle_count.cmp(&a.handle_count)),
            TuiSort::Pid => list.sort_by(|a, b| a.identity.pid.cmp(&b.identity.pid)),
        }
        list
    }

    fn selected_process(&self) -> Option<ProcessSnapshot> {
        let list = self.filtered_sorted_processes();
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

    fn apply_manual_action(&mut self, action: char) {
        let Some(p) = self.selected_process() else {
            self.status_toast = "No process selected".into();
            return;
        };
        let pid = p.identity.pid;
        let name = p.name;

        let res = match action {
            'b' => set_process_priority(pid, PriorityClass::BelowNormal)
                .map(|_| format!("PID {pid} ({name}): Priority -> BelowNormal")),
            'n' => set_process_priority(pid, PriorityClass::Normal)
                .map(|_| format!("PID {pid} ({name}): Priority -> Normal")),
            'k' => {
                let e_cores = self.runtime.e_core_ids().to_vec();
                if e_cores.is_empty() {
                    self.status_toast = "CPU is not hybrid (no E-cores available)".into();
                    return;
                }
                set_process_default_cpu_sets(pid, &e_cores)
                    .map(|_| format!("PID {pid} ({name}): Placed onto {} E-cores", e_cores.len()))
            }
            'a' => set_process_default_cpu_sets(pid, &[])
                .map(|_| format!("PID {pid} ({name}): CPU Sets cleared (All cores)")),
            'o' => set_process_eco_qos(pid, EcoQosState::Enabled)
                .map(|_| format!("PID {pid} ({name}): EcoQoS (Efficiency Mode) -> Enabled")),
            't' => trim_process_working_set(pid)
                .map(|_| format!("PID {pid} ({name}): Working set trimmed")),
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
                    self.proc_table_state.select(Some(0));
                }
                KeyCode::Enter => {
                    self.filter_mode = false;
                }
                KeyCode::Backspace => {
                    self.filter_query.pop();
                    self.proc_table_state.select(Some(0));
                }
                KeyCode::Char(c) => {
                    self.filter_query.push(c);
                    self.proc_table_state.select(Some(0));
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
                let now_ms = unix_now_ms();
                let restored = self.runtime.restore_all(now_ms);
                self.active_restraints = 0;
                self.status_toast = format!(
                    "Restored {} governor adjustment(s) to OS defaults",
                    restored.len()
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
                self.status_toast = "Sorted processes by CPU%".into();
            }
            KeyCode::Char('m') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Mem;
                self.status_toast = "Sorted processes by Memory (RSS)".into();
            }
            KeyCode::Char('h') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Handles;
                self.status_toast = "Sorted processes by Handle count".into();
            }
            KeyCode::Char('p') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Pid;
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
                self.status_toast = if self.show_app_groups {
                    "Showing App Groups view".into()
                } else {
                    "Showing Subtree-Sorted Process Tree view".into()
                };
            }
            KeyCode::Char('l') if self.active_tab == ActiveTab::Ports => {
                self.ports_listening_only = !self.ports_listening_only;
                self.port_scroll = 0;
                self.status_toast = if self.ports_listening_only {
                    "Ports filter: LISTENING / bound UDP".into()
                } else {
                    "Ports filter: ALL endpoints".into()
                };
            }
            _ => {}
        }
        false
    }

    fn move_selection(&mut self, delta: isize) {
        match self.active_tab {
            ActiveTab::Processes => {
                let len = self.filtered_sorted_processes().len();
                if len == 0 {
                    self.proc_table_state.select(None);
                    return;
                }
                let cur = self.proc_table_state.selected().unwrap_or(0) as isize;
                let next = (cur + delta).clamp(0, len.saturating_sub(1) as isize) as usize;
                self.proc_table_state.select(Some(next));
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

    fn render(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Length(5),
                Constraint::Min(8),
                Constraint::Length(3),
            ])
            .split(area);

        self.render_header(frame, chunks[0]);
        self.render_telemetry_cards(frame, chunks[1]);

        match self.active_tab {
            ActiveTab::Processes => self.render_processes_tab(frame, chunks[2]),
            ActiveTab::TreeGroups => self.render_tree_groups_tab(frame, chunks[2]),
            ActiveTab::Ports => self.render_ports_tab(frame, chunks[2]),
            ActiveTab::Governor => self.render_governor_tab(frame, chunks[2]),
        }

        self.render_footer(frame, chunks[3]);

        if self.inspect_modal.is_some() {
            self.render_inspect_modal(frame, area);
        }
    }

    fn render_header(&self, frame: &mut Frame, area: Rect) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(44), Constraint::Length(56)])
            .split(area);

        let titles = [
            "[1] Processes",
            "[2] Tree/Groups",
            "[3] Ports",
            "[4] Governor",
        ]
        .iter()
        .map(|t| Line::from(*t))
        .collect::<Vec<_>>();

        let tabs = Tabs::new(titles)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" TaskGov-RS (Windows Resource Governor) "),
            )
            .select(self.active_tab.index())
            .style(Style::default().fg(Color::Gray))
            .highlight_style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            );
        frame.render_widget(tabs, cols[0]);

        let topo = self.collector.cpu_topology();
        let s = self.snapshot.sample;
        let (mode_str, mode_color) = if self.runtime.config().dry_run {
            ("DRY-RUN", Color::Yellow)
        } else {
            ("ENFORCE", Color::LightRed)
        };
        let cpu_badge = if topo.is_hybrid {
            format!(
                "{}P+{}E",
                topo.performance_core_count, topo.efficiency_core_count
            )
        } else {
            format!("{}C", topo.logical_count)
        };

        let status = Paragraph::new(Line::from(vec![
            Span::styled(
                format!(" {mode_str} "),
                Style::default()
                    .fg(Color::Black)
                    .bg(mode_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!(
                " {cpu_badge} | Self {:.2}% | {:.1} MiB | H:{}",
                s.self_kpi.cpu_percent,
                s.self_kpi.rss_bytes as f64 / (1024.0 * 1024.0),
                s.self_kpi.handle_count
            )),
        ]))
        .block(Block::default().borders(Borders::ALL).title(" Live KPI "));
        frame.render_widget(status, cols[1]);
    }

    fn render_telemetry_cards(&self, frame: &mut Frame, area: Rect) {
        let cards = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(25),
                Constraint::Percentage(25),
                Constraint::Percentage(25),
                Constraint::Percentage(25),
            ])
            .split(area);

        let s = self.snapshot.sample;
        let cpu_series: Vec<u64> = self
            .collector
            .history()
            .iter()
            .map(|h| h.total_cpu_percent.round().clamp(0.0, 100.0) as u64)
            .collect();
        let ram_series: Vec<u64> = self
            .collector
            .history()
            .iter()
            .map(|h| h.memory_load_percent.min(100) as u64)
            .collect();

        // Card 1: CPU Gauge + Sparkline
        let cpu_box = Block::default()
            .borders(Borders::ALL)
            .title(format!(" CPU {:5.1}% ", s.total_cpu_percent));
        let cpu_inner = cpu_box.inner(cards[0]);
        frame.render_widget(cpu_box, cards[0]);
        let cpu_split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(cpu_inner);
        let cpu_color = if s.total_cpu_percent > 80.0 {
            Color::Red
        } else if s.total_cpu_percent > 50.0 {
            Color::Yellow
        } else {
            Color::Green
        };
        frame.render_widget(
            Gauge::default()
                .gauge_style(Style::default().fg(cpu_color))
                .percent(s.total_cpu_percent.round().clamp(0.0, 100.0) as u16)
                .label(format!("{} procs / {} thr", s.process_count, s.thread_count)),
            cpu_split[0],
        );
        frame.render_widget(
            Sparkline::default()
                .data(&cpu_series)
                .max(100)
                .style(Style::default().fg(cpu_color)),
            cpu_split[1],
        );

        // Card 2: RAM Gauge + Sparkline
        let ram_used_gib = s.used_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let ram_tot_gib = s.total_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let ram_box = Block::default()
            .borders(Borders::ALL)
            .title(format!(" RAM {}% ", s.memory_load_percent));
        let ram_inner = ram_box.inner(cards[1]);
        frame.render_widget(ram_box, cards[1]);
        let ram_split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(ram_inner);
        let ram_color = if s.memory_load_percent >= 85 {
            Color::Red
        } else if s.memory_load_percent >= 70 {
            Color::Yellow
        } else {
            Color::Cyan
        };
        frame.render_widget(
            Gauge::default()
                .gauge_style(Style::default().fg(ram_color))
                .percent(s.memory_load_percent.min(100) as u16)
                .label(format!("{ram_used_gib:.1}/{ram_tot_gib:.1} GiB")),
            ram_split[0],
        );
        frame.render_widget(
            Sparkline::default()
                .data(&ram_series)
                .max(100)
                .style(Style::default().fg(ram_color)),
            ram_split[1],
        );

        // Card 3: GPU & Disk I/O
        let gpu_line = match s.gpu_percent {
            Some(pct) => {
                let mem_mib = s
                    .gpu_dedicated_used_bytes
                    .unwrap_or(0)
                    .max(s.gpu_shared_used_bytes.unwrap_or(0)) as f64
                    / (1024.0 * 1024.0);
                format!("GPU : {:5.1}% ({:.0} MiB)", pct, mem_mib)
            }
            None => "GPU : disabled / n/a".to_string(),
        };
        let io_card = Paragraph::new(vec![
            Line::from(gpu_line),
            Line::from(format!("Disk R: {}", fmt_rate(s.total_io_read_bps))),
            Line::from(format!("Disk W: {}", fmt_rate(s.total_io_write_bps))),
        ])
        .block(Block::default().borders(Borders::ALL).title(" GPU & Disk I/O "));
        frame.render_widget(io_card, cards[2]);

        // Card 4: Network & Foreground
        let fg_name = s
            .foreground_pid
            .and_then(|pid| {
                self.snapshot
                    .processes
                    .iter()
                    .find(|p| p.identity.pid == pid)
                    .map(|p| format!("{} ({pid})", p.name))
            })
            .unwrap_or_else(|| "-".into());
        let net_card = Paragraph::new(vec![
            Line::from(format!("Net RX: {}", fmt_rate(s.net_rx_bps))),
            Line::from(format!("Net TX: {}", fmt_rate(s.net_tx_bps))),
            Line::from(Span::styled(
                format!("FG    : {fg_name}"),
                Style::default().fg(Color::Magenta),
            )),
        ])
        .block(Block::default().borders(Borders::ALL).title(" Network & FG "));
        frame.render_widget(net_card, cards[3]);
    }

    fn render_processes_tab(&mut self, frame: &mut Frame, area: Rect) {
        let rows_data = self.filtered_sorted_processes();
        let total = rows_data.len();

        let title = if self.filter_mode {
            format!(
                " Processes ({total}) | Sort: {} | Filter: {}_ (Enter=apply, Esc=clear) ",
                self.sort_by.label(),
                self.filter_query
            )
        } else if !self.filter_query.is_empty() {
            format!(
                " Processes ({total}) | Sort: {} | Filter: '{}' ('/' to edit) ",
                self.sort_by.label(),
                self.filter_query
            )
        } else {
            format!(" Processes ({total}) | Sort: {} ", self.sort_by.label())
        };

        let header = Row::new(vec![
            Cell::from("PID"),
            Cell::from("PPID"),
            Cell::from("NAME"),
            Cell::from("CPU %"),
            Cell::from("RSS"),
            Cell::from("PRIVATE"),
            Cell::from("HANDLES"),
            Cell::from("THRDS"),
            Cell::from("I/O R+W"),
        ])
        .style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = rows_data
            .iter()
            .map(|p| {
                let name = if p.is_foreground {
                    format!("* {}", p.name)
                } else {
                    p.name.clone()
                };
                let style = if p.is_foreground {
                    Style::default().fg(Color::Magenta)
                } else if p.cpu_percent >= 20.0 {
                    Style::default().fg(Color::LightRed)
                } else {
                    Style::default()
                };
                Row::new(vec![
                    Cell::from(format!("{:>6}", p.identity.pid)),
                    Cell::from(format!("{:>6}", p.parent_pid)),
                    Cell::from(name),
                    Cell::from(format!("{:>5.1}%", p.cpu_percent)),
                    Cell::from(fmt_mib(p.working_set_bytes)),
                    Cell::from(fmt_mib(p.private_bytes)),
                    Cell::from(format!("{:>7}", p.handle_count)),
                    Cell::from(format!("{:>5}", p.thread_count)),
                    Cell::from(fmt_rate(
                        p.io_read_bytes_per_sec
                            .saturating_add(p.io_write_bytes_per_sec),
                    )),
                ])
                .style(style)
            })
            .collect();

        let table = Table::new(
            rows,
            [
                Constraint::Length(7),
                Constraint::Length(7),
                Constraint::Min(22),
                Constraint::Length(7),
                Constraint::Length(11),
                Constraint::Length(11),
                Constraint::Length(8),
                Constraint::Length(6),
                Constraint::Length(12),
            ],
        )
        .header(header)
        .block(Block::default().borders(Borders::ALL).title(title))
        .row_highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        );

        frame.render_stateful_widget(table, area, &mut self.proc_table_state);
    }

    fn render_tree_groups_tab(&mut self, frame: &mut Frame, area: Rect) {
        if self.show_app_groups {
            let groups: Vec<AppGroupSummary> = build_app_groups(&self.snapshot.processes);
            let max_scroll = groups.len().saturating_sub(1);
            self.tree_scroll = self.tree_scroll.min(max_scroll);

            let header = Row::new(vec![
                "APP GROUP",
                "PROCS",
                "CPU %",
                "TOTAL RSS",
                "PRIVATE",
                "HANDLES",
                "THREADS",
            ])
            .style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            );

            let rows: Vec<Row> = groups
                .iter()
                .skip(self.tree_scroll)
                .map(|g| {
                    let style = if g.has_foreground {
                        Style::default().fg(Color::Magenta)
                    } else {
                        Style::default()
                    };
                    Row::new(vec![
                        Cell::from(if g.has_foreground {
                            format!("* {}", g.name)
                        } else {
                            g.name.clone()
                        }),
                        Cell::from(format!("{:>5}", g.process_count)),
                        Cell::from(format!("{:>5.1}%", g.total_cpu_percent)),
                        Cell::from(fmt_mib(g.total_working_set_bytes)),
                        Cell::from(fmt_mib(g.total_private_bytes)),
                        Cell::from(format!("{:>7}", g.total_handles)),
                        Cell::from(format!("{:>7}", g.total_threads)),
                    ])
                    .style(style)
                })
                .collect();

            let table = Table::new(
                rows,
                [
                    Constraint::Min(24),
                    Constraint::Length(7),
                    Constraint::Length(8),
                    Constraint::Length(12),
                    Constraint::Length(12),
                    Constraint::Length(9),
                    Constraint::Length(9),
                ],
            )
            .header(header)
            .block(Block::default().borders(Borders::ALL).title(format!(
                " App Groups ({}) — press 'g' for Process Tree ",
                groups.len()
            )));
            frame.render_widget(table, area);
        } else {
            let forest = build_process_tree(&self.snapshot.processes);
            let mut lines = Vec::new();
            let len = forest.len();
            for (idx, root) in forest.iter().enumerate() {
                flatten_tree_lines(root, "", idx + 1 == len, 0, &mut lines);
            }
            let max_scroll = lines.len().saturating_sub(1);
            self.tree_scroll = self.tree_scroll.min(max_scroll);

            let items: Vec<ListItem> = lines
                .into_iter()
                .skip(self.tree_scroll)
                .map(ListItem::new)
                .collect();
            let list = List::new(items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Subtree-Sorted Process Tree — press 'g' for App Groups "),
            );
            frame.render_widget(list, area);
        }
    }

    fn render_ports_tab(&mut self, frame: &mut Frame, area: Rect) {
        if let Some(err) = &self.ports_error {
            let msg = Paragraph::new(format!("Unable to query ports: {err}"))
                .block(Block::default().borders(Borders::ALL).title(" Network Ports "));
            frame.render_widget(msg, area);
            return;
        }

        let filtered: Vec<&PortEntry> = self
            .ports
            .iter()
            .filter(|p| {
                if self.ports_listening_only && p.protocol.starts_with("TCP") {
                    p.state.as_deref() == Some("LISTEN")
                } else {
                    true
                }
            })
            .collect();

        let max_scroll = filtered.len().saturating_sub(1);
        self.port_scroll = self.port_scroll.min(max_scroll);

        let header = Row::new(vec!["PROTO", "LOCAL", "REMOTE", "STATE", "PID", "PROCESS"]).style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        );

        let rows: Vec<Row> = filtered
            .iter()
            .skip(self.port_scroll)
            .map(|p| {
                let local = format!("{}:{}", p.local_addr, p.local_port);
                let remote = match (&p.remote_addr, p.remote_port) {
                    (Some(a), Some(port)) if port > 0 => format!("{a}:{port}"),
                    _ => "*:*".into(),
                };
                Row::new(vec![
                    Cell::from(p.protocol.clone()),
                    Cell::from(local),
                    Cell::from(remote),
                    Cell::from(p.state.as_deref().unwrap_or("-").to_string()),
                    Cell::from(format!("{:>6}", p.pid)),
                    Cell::from(p.process_name.clone()),
                ])
            })
            .collect();

        let title = format!(
            " Network Endpoints ({}) | Filter: {} ('l' to toggle, 'r' to refresh) ",
            filtered.len(),
            if self.ports_listening_only {
                "LISTENING"
            } else {
                "ALL"
            }
        );

        let table = Table::new(
            rows,
            [
                Constraint::Length(6),
                Constraint::Length(24),
                Constraint::Length(24),
                Constraint::Length(12),
                Constraint::Length(7),
                Constraint::Min(18),
            ],
        )
        .header(header)
        .block(Block::default().borders(Borders::ALL).title(title));
        frame.render_widget(table, area);
    }

    fn render_governor_tab(&mut self, frame: &mut Frame, area: Rect) {
        let split = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(36), Constraint::Percentage(64)])
            .split(area);

        let cfg = self.runtime.config();
        let mut policy_lines = vec![
            Line::from(vec![
                Span::raw("Mode       : "),
                Span::styled(
                    if cfg.dry_run {
                        "DRY-RUN (safe preview)"
                    } else {
                        "ENFORCE (active)"
                    },
                    Style::default()
                        .fg(if cfg.dry_run {
                            Color::Yellow
                        } else {
                            Color::LightRed
                        })
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(format!("Restrained : {} active", self.active_restraints)),
            Line::from(format!("Denylist   : {} critical system procs", cfg.denylist.len())),
            Line::from(""),
            Line::from(Span::styled(
                "ProBalance Policy:",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(format!(
                "  Trigger  : Proc >= {:.0}% & Sys >= {:.0}% ({}t)",
                cfg.probalance.cpu_threshold_percent,
                cfg.probalance.system_cpu_trigger_percent,
                cfg.probalance.sustain_ticks
            )),
            Line::from(format!(
                "  Release  : Proc <= {:.0}% ({}t) | FG Instant",
                cfg.probalance.release_cpu_percent, cfg.probalance.release_ticks
            )),
            Line::from(format!(
                "  Actions  : {:?} | E-Cores={} | EcoQoS={}",
                cfg.probalance.target_priority,
                cfg.probalance.assign_efficiency_cores,
                cfg.probalance.enable_eco_qos
            )),
            Line::from(""),
            Line::from(Span::styled(
                "SmartTrim Memory Guard:",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(format!(
                "  Trigger  : RAM >= {}% | RSS >= {} MiB | CPU <= {:.1}%",
                cfg.memory_guard.system_memory_threshold_percent,
                cfg.memory_guard.min_process_rss_mib,
                cfg.memory_guard.max_process_cpu_percent
            )),
            Line::from(format!("  Cooldown : {}s", cfg.memory_guard.cooldown_secs)),
            Line::from(""),
            Line::from(Span::styled(
                format!("Loaded Rules ({}):", cfg.rules.len()),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )),
        ];
        for r in &cfg.rules {
            policy_lines.push(Line::from(format!("  - {}", r.name)));
        }

        let left = Paragraph::new(policy_lines)
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Governor Policy ('e' toggle, 'x' restore) "),
            );
        frame.render_widget(left, split[0]);

        let mut log_entries: Vec<&GovernorDecision> = self.runtime.decision_log().iter().collect();
        log_entries.reverse();
        let max_scroll = log_entries.len().saturating_sub(1);
        self.gov_scroll = self.gov_scroll.min(max_scroll);

        let items: Vec<ListItem> = if log_entries.is_empty() {
            vec![ListItem::new(
                "No governor interventions triggered yet (system load within thresholds).",
            )]
        } else {
            log_entries
                .into_iter()
                .skip(self.gov_scroll)
                .map(|d| {
                    let (tag, color) = match d.outcome {
                        DecisionOutcome::DryRunLogged => ("DRY-RUN", Color::Yellow),
                        DecisionOutcome::Applied => ("APPLIED", Color::Green),
                        DecisionOutcome::AccessDeniedBackoff => ("DENIED ", Color::DarkGray),
                        DecisionOutcome::Planned => ("PLANNED", Color::Cyan),
                        DecisionOutcome::Failed(_) => ("FAILED ", Color::Red),
                    };
                    let src = match &d.source {
                        RuleSource::ProBalance => "ProBalance".to_string(),
                        RuleSource::StaticRule(n) => format!("Rule:{n}"),
                        RuleSource::MemoryGuard => "SmartTrim".to_string(),
                        RuleSource::PowerProfile(n) => format!("Power:{n}"),
                        RuleSource::ShutdownRestore => "Restore".to_string(),
                    };
                    let act = compact_action(&d.action);
                    let pid_s = d
                        .pid
                        .map(|p| format!("PID {p}"))
                        .unwrap_or_else(|| "SYS".into());
                    ListItem::new(Line::from(vec![
                        Span::styled(format!("[{tag}] "), Style::default().fg(color)),
                        Span::styled(
                            format!("{} ({pid_s}) ", d.process_name),
                            Style::default().add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(format!("({src}) -> {act}")),
                    ]))
                })
                .collect()
        };

        let right = List::new(items).block(Block::default().borders(Borders::ALL).title(format!(
            " Decision Audit RingBuffer ({}/{}) ",
            self.runtime.decision_log().len(),
            self.runtime.decision_log().capacity()
        )));
        frame.render_widget(right, split[1]);
    }

    fn render_footer(&self, frame: &mut Frame, area: Rect) {
        let hints = match self.active_tab {
            ActiveTab::Processes => {
                "[1-4/Tab] Tabs | [↑/↓] Move | [/] Filter | [c/m/h/p] Sort | [Enter] Inspect | [b/n] Prio | [k/a] E-Core/All | [o] Eco | [t] Trim | [e] Mode | [q] Quit"
            }
            ActiveTab::TreeGroups => {
                "[1-4/Tab] Tabs | [↑/↓] Scroll | [g] Toggle Tree/Groups | [e] Dry-Run/Enforce | [x] RestoreAll | [q] Quit"
            }
            ActiveTab::Ports => {
                "[1-4/Tab] Tabs | [↑/↓] Scroll | [l] Toggle Listening/All | [r] Refresh | [e] Dry-Run/Enforce | [q] Quit"
            }
            ActiveTab::Governor => {
                "[1-4/Tab] Tabs | [↑/↓] Scroll Log | [e] Toggle Dry-Run/Enforce | [x] RestoreAll | [r] Refresh | [q] Quit"
            }
        };

        let footer = Paragraph::new(vec![
            Line::from(Span::styled(
                self.status_toast.as_str(),
                Style::default().fg(Color::Yellow),
            )),
            Line::from(Span::styled(hints, Style::default().fg(Color::Gray))),
        ])
        .block(Block::default().borders(Borders::TOP));
        frame.render_widget(footer, area);
    }

    fn render_inspect_modal(&self, frame: &mut Frame, area: Rect) {
        let Some(m) = &self.inspect_modal else {
            return;
        };
        let popup = centered_rect(76, 60, area);
        frame.render_widget(Clear, popup);

        let mut lines = vec![
            Line::from(Span::styled(
                format!("{} (PID {})", m.name, m.pid),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(format!(
                "Image Path : {}",
                m.image_path.as_deref().unwrap_or("<unavailable>")
            )),
            Line::from(format!(
                "CPU: {:.1}% | RSS: {} | Threads: {} | Handles: {}",
                m.cpu_percent,
                fmt_mib(m.rss_bytes),
                m.threads,
                m.handle_count
            )),
            Line::from(""),
        ];

        if let Some(hs) = &m.handles {
            lines.push(Line::from(Span::styled(
                format!("Decoded Kernel Handles ({} total):", hs.total_handles),
                Style::default().fg(Color::Yellow),
            )));
            let summary: Vec<String> = hs
                .by_type
                .iter()
                .take(10)
                .map(|t| format!("{}: {}", t.type_name, t.count))
                .collect();
            lines.push(Line::from(format!("  {}", summary.join(", "))));
        } else {
            lines.push(Line::from(
                "Kernel Handles: <access denied or unavailable for this process>",
            ));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "Press [Esc] or [Enter] to close",
            Style::default().fg(Color::Gray),
        )));

        let block = Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Cyan))
                    .title(" Process Inspector "),
            );
        frame.render_widget(block, popup);
    }
}

/// Runs the interactive `ratatui` TUI event loop.
pub fn run_tui(opts: TuiOptions) -> Result<(), Box<dyn std::error::Error>> {
    let mut app = TuiApp::new(&opts)?;
    let mut guard = TerminalGuard::init()?;

    let tick_rate = Duration::from_millis(opts.interval_ms.max(250));
    let mut last_tick = Instant::now();

    loop {
        guard.terminal.draw(|frame| app.render(frame))?;

        let timeout = tick_rate.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            if let Event::Key(key) = event::read()? {
                // On Windows, crossterm delivers Press and Release events; react only on Press.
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

    // Restore any restrained processes & power plan cleanly before exiting.
    let _ = app.runtime.restore_all(unix_now_ms());
    drop(guard);
    Ok(())
}

fn flatten_tree_lines(
    node: &ProcessTreeNode,
    prefix: &str,
    is_last: bool,
    depth: usize,
    out: &mut Vec<Line<'static>>,
) {
    let branch = if depth == 0 {
        ""
    } else if is_last {
        "`-- "
    } else {
        "|-- "
    };
    let fg = if node.is_foreground {
        " [FG]"
    } else if node.subtree_has_foreground {
        " [FG-TREE]"
    } else {
        ""
    };
    let sub = if node.subtree_process_count > 1 {
        format!(
            " [Sub:{}p CPU {:4.1}% RSS {}]",
            node.subtree_process_count,
            node.subtree_cpu_percent,
            fmt_mib(node.subtree_working_set_bytes)
        )
    } else {
        String::new()
    };

    let text = format!(
        "{prefix}{branch}{} ({}) CPU {:4.1}% RSS {}{}{}",
        node.name,
        node.pid,
        node.cpu_percent,
        fmt_mib(node.working_set_bytes),
        sub,
        fg
    );
    let style = if node.is_foreground {
        Style::default()
            .fg(Color::Magenta)
            .add_modifier(Modifier::BOLD)
    } else if node.subtree_cpu_percent >= 20.0 {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default()
    };
    out.push(Line::from(Span::styled(text, style)));

    let next_prefix = if depth == 0 {
        String::new()
    } else if is_last {
        format!("{prefix}    ")
    } else {
        format!("{prefix}|   ")
    };
    let len = node.children.len();
    for (idx, child) in node.children.iter().enumerate() {
        flatten_tree_lines(child, &next_prefix, idx + 1 == len, depth + 1, out);
    }
}

fn compact_action(action: &GovernorAction) -> String {
    match action {
        GovernorAction::RestrainProcess {
            priority,
            core_tier,
            eco_qos,
        } => format!("Restrain({priority:?}, {core_tier:?}, {eco_qos:?})"),
        GovernorAction::RestoreProcess { priority, .. } => format!("Restore({priority:?})"),
        GovernorAction::ApplyStaticRule {
            priority,
            core_tier,
            eco_qos,
            ..
        } => format!("Rule(prio={priority:?}, cores={core_tier:?}, eco={eco_qos:?})"),
        GovernorAction::TrimWorkingSet { rss_bytes, .. } => {
            format!("SmartTrim({})", fmt_mib(*rss_bytes))
        }
        GovernorAction::SwitchPowerPlan { plan_name, .. } => format!("Power({plan_name})"),
        GovernorAction::RestorePowerPlan { target_guid } => format!("RestorePower({target_guid})"),
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vert[1])[1]
}

fn fmt_mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

fn fmt_rate(bps: u64) -> String {
    if bps >= 1024 * 1024 {
        format!("{:.1} MiB/s", bps as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} KiB/s", bps as f64 / 1024.0)
    }
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
