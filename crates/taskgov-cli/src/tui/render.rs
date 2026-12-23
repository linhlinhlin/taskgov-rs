//! `ratatui` widget rendering for the TaskGov-RS 4-tab live TUI dashboard.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, Gauge, List, ListItem, Paragraph, Row, Sparkline, Table, Tabs,
    Wrap,
};
use ratatui::Frame;
use taskgov_core::{
    build_app_groups, build_process_tree, AppGroupSummary, PartitionModeDto, PortEntry,
    ProcessTreeNode,
};
use taskgov_policy::{DecisionOutcome, GovernorDecision};

use super::{ActiveTab, TuiApp};
use crate::format::{compact_action, fmt_mib, fmt_rate, outcome_tag, source_label};

impl TuiApp {
    pub(super) fn render(&mut self, frame: &mut Frame) {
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
            .constraints([Constraint::Min(44), Constraint::Length(60)])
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
                    .title(" TaskGov-RS v0.3 (Deterministic Windows Resource Governor) "),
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
        let cpu_badge = match topo.partition.mode {
            PartitionModeDto::HybridPE => format!(
                "{}P+{}E",
                topo.performance_core_count, topo.efficiency_core_count
            ),
            PartitionModeDto::UniformSmtReserve => {
                format!("{}T(SMT-Res)", topo.logical_count)
            }
            PartitionModeDto::SingleCoreNone => format!("{}C", topo.logical_count),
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
                .label(format!(
                    "{} procs / {} thr",
                    s.process_count, s.thread_count
                )),
            cpu_split[0],
        );
        frame.render_widget(
            Sparkline::default()
                .data(&cpu_series)
                .max(100)
                .style(Style::default().fg(cpu_color)),
            cpu_split[1],
        );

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

        let gpu_line = match s.gpu_percent {
            Some(pct) => {
                let mem_mib = s
                    .gpu_dedicated_used_bytes
                    .unwrap_or(0)
                    .max(s.gpu_shared_used_bytes.unwrap_or(0)) as f64
                    / (1024.0 * 1024.0);
                format!("GPU : {pct:5.1}% ({mem_mib:.0} MiB)")
            }
            None => "GPU : disabled / n/a".to_string(),
        };
        let conformal_line = match s.conformal_latency {
            Some(c) => format!(
                "q_hat: {:.2}ms (b={:.1}ms)",
                c.conformal_upper_ms, c.budget_ms
            ),
            None => "q_hat: n/a".to_string(),
        };
        let io_card = Paragraph::new(vec![
            Line::from(gpu_line),
            Line::from(format!(
                "I/O : R {} / W {}",
                fmt_rate(s.total_io_read_bps),
                fmt_rate(s.total_io_write_bps)
            )),
            Line::from(Span::styled(
                conformal_line,
                Style::default().fg(Color::Cyan),
            )),
        ])
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" GPU / Conformal "),
        );
        frame.render_widget(io_card, cards[2]);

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
        let wct_line = format!(
            "uPIP: {} blk | {} dlk",
            self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
            self.snapshot.wct_dependency.deadlock_cycle_pids.len()
        );
        let net_card = Paragraph::new(vec![
            Line::from(format!(
                "Net : {} / {}",
                fmt_rate(s.net_rx_bps),
                fmt_rate(s.net_tx_bps)
            )),
            Line::from(Span::styled(
                format!("FG  : {fg_name}"),
                Style::default().fg(Color::Magenta),
            )),
            Line::from(Span::styled(wct_line, Style::default().fg(Color::Green))),
        ])
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Network / uPIP-WCT "),
        );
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
            Cell::from("PF/s"),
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
                    Cell::from(format!("{:>6.0}", p.page_fault_rate_per_sec)),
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
                Constraint::Length(7),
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
            let msg = Paragraph::new(format!("Unable to query ports: {err}")).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Network Ports "),
            );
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
            " Network Endpoints ({}) | Filter: {} ('l' toggle, 'r' refresh) ",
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
                        "ENFORCE (Zero-TOCTOU)"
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
            Line::from(format!(
                "Restrained : {} enforced / {} active",
                self.enforced_restraints, self.active_restraints
            )),
            Line::from(format!(
                "Partition  : {:?} (bg={})",
                self.collector.cpu_topology().partition.mode,
                self.runtime.background_pool_ids().len()
            )),
            Line::from(format!(
                "Conformal  : enabled={} | budget={:.1}ms",
                cfg.probalance.enable_conformal_gating, cfg.probalance.latency_budget_ms
            )),
            Line::from(format!(
                "uPIP-WCT   : enabled={} | blockers={}",
                cfg.probalance.enable_wct_priority_inheritance,
                self.snapshot.wct_dependency.acyclic_blocker_pids.len()
            )),
            Line::from(""),
            Line::from(Span::styled(
                "SmartTrim v2 (Refault-Aware):",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(format!(
                "  RAM>={}% | RSS>={}MiB | PF>{:.0}/s backoff",
                cfg.memory_guard.system_memory_threshold_percent,
                cfg.memory_guard.min_process_rss_mib,
                cfg.memory_guard.refault_rate_threshold_per_sec,
            )),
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
                    let color = match d.outcome {
                        DecisionOutcome::DryRunLogged => Color::Yellow,
                        DecisionOutcome::Applied => Color::Green,
                        DecisionOutcome::DiagnosticOnly => Color::Magenta,
                        DecisionOutcome::AccessDeniedBackoff => Color::DarkGray,
                        DecisionOutcome::IdentityMismatchSkipped => Color::LightYellow,
                        DecisionOutcome::Planned => Color::Cyan,
                        DecisionOutcome::Failed(_) => Color::Red,
                    };
                    let tag = outcome_tag(&d.outcome);
                    let src = source_label(&d.source);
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
                "[1-4/Tab] Tabs | [↑/↓] Move | [/] Filter | [c/m/h/p] Sort | [Enter] Inspect | [b/n] Prio | [k/a] BgPool/All | [o] Eco | [t] Trim | [e] Mode | [q] Quit"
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

        let block = Paragraph::new(lines).wrap(Wrap { trim: false }).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan))
                .title(" Process Inspector "),
        );
        frame.render_widget(block, popup);
    }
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
