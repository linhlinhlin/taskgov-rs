//! Main 4-tab view rendering (`Processes`, `Tree/Groups`, `Ports`, `Governor`) for `wtm tui`.
//!
//! Header, 5-dimension RingBuffer sparklines, status ribbon, footer, and inspect modal live in
//! [`super::render_cards`] to stay cleanly modular and well under the 900 LOC gate.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, List, ListItem, Paragraph, Row, Table, Wrap};
use ratatui::Frame;
use taskgov_core::{
    build_app_groups, build_process_tree, AppGroupSummary, PortEntry, ProcessTreeNode,
};
use taskgov_policy::DecisionOutcome;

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
                Constraint::Length(1),
                Constraint::Min(8),
                Constraint::Length(3),
            ])
            .split(area);

        self.render_header(frame, chunks[0]);
        self.render_telemetry_cards(frame, chunks[1]);
        self.render_signal_ribbon(frame, chunks[2]);

        match self.active_tab {
            ActiveTab::Processes => self.render_processes_tab(frame, chunks[3]),
            ActiveTab::TreeGroups => self.render_tree_groups_tab(frame, chunks[3]),
            ActiveTab::Ports => self.render_ports_tab(frame, chunks[3]),
            ActiveTab::Governor => self.render_governor_tab(frame, chunks[3]),
        }

        self.render_footer(frame, chunks[4]);

        if self.inspect_modal.is_some() {
            self.render_inspect_modal(frame, area);
        }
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

        let cfg = self.governor_config();
        let is_dry = self.is_dry_run();
        let mut policy_lines = vec![
            Line::from(format!(
                "Backend    : {}",
                if self.is_service_client() {
                    "24/7 Service Named Pipe IPC"
                } else {
                    "Standalone Local Governor"
                }
            )),
            Line::from(vec![
                Span::raw("Mode       : "),
                Span::styled(
                    if is_dry {
                        "DRY-RUN (safe preview)"
                    } else {
                        "ENFORCE (Zero-TOCTOU)"
                    },
                    Style::default()
                        .fg(if is_dry {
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
                self.topology().partition.mode,
                self.background_pool_ids().len()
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

        let log_entries = self.decision_log_newest_first();
        let log_len = log_entries.len();
        let max_scroll = log_len.saturating_sub(1);
        self.gov_scroll = self.gov_scroll.min(max_scroll);

        let items: Vec<ListItem> = if log_entries.is_empty() {
            vec![ListItem::new(
                "No governor interventions triggered yet (system load within thresholds).",
            )]
        } else {
            log_entries
                .iter()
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
            " Decision Audit RingBuffer ({log_len}/{}) ",
            self.decision_capacity()
        )));
        frame.render_widget(right, split[1]);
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
