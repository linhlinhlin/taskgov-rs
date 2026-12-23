//! Header, 5-dimension history sparkline strip (CPU / RAM / GPU / Disk I/O / Network),
//! live Conformal/uPIP status ribbon, footer, and inspect modal for `wtm tui`.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Gauge, Paragraph, Sparkline, Tabs, Wrap};
use ratatui::Frame;
use taskgov_core::PartitionModeDto;

use super::{ActiveTab, TuiApp};
use crate::format::{fmt_mib, fmt_rate};

impl TuiApp {
    pub(super) fn render_header(&self, frame: &mut Frame, area: Rect) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(42), Constraint::Length(74)])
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
                    .border_style(Style::default().fg(Color::DarkGray))
                    .title(" TASKGOV-RS v0.3 "),
            )
            .select(self.active_tab.index())
            .style(Style::default().fg(Color::DarkGray))
            .highlight_style(
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            );
        frame.render_widget(tabs, cols[0]);

        let topo = self.topology();
        let s = self.snapshot.sample;
        let (mode_str, mode_fg, mode_bg) = if self.is_dry_run() {
            ("DRY-RUN", Color::White, Color::DarkGray)
        } else {
            ("ENFORCE", Color::White, Color::Red)
        };
        let (link_str, link_color) = if self.is_service_client() {
            if self.is_service_connected() {
                ("● SVC IPC", Color::Red)
            } else {
                ("○ SVC LOST", Color::DarkGray)
            }
        } else {
            ("● LOCAL", Color::Red)
        };
        let cpu_badge = match topo.partition.mode {
            PartitionModeDto::HybridPE => format!(
                "{}P+{}E",
                topo.performance_core_count, topo.efficiency_core_count
            ),
            PartitionModeDto::UniformSmtReserve => format!("{}T(SMT)", topo.logical_count),
            PartitionModeDto::SingleCoreNone => format!("{}C", topo.logical_count),
        };

        let kpi_text = if self.is_service_client() {
            let svc_mib = s.self_kpi.rss_bytes as f64 / (1024.0 * 1024.0);
            let ui_mib = self.ui_rss_bytes as f64 / (1024.0 * 1024.0);
            format!(
                " {cpu_badge} | Svc:{:.2}% {:.1}M + UI:{:.1}M = {:.1}M",
                s.self_kpi.cpu_percent,
                svc_mib,
                ui_mib,
                svc_mib + ui_mib
            )
        } else {
            format!(
                " {cpu_badge} | Self {:.2}% | {:.1} MiB | H:{}",
                s.self_kpi.cpu_percent,
                s.self_kpi.rss_bytes as f64 / (1024.0 * 1024.0),
                s.self_kpi.handle_count
            )
        };

        let status = Paragraph::new(Line::from(vec![
            Span::styled(
                format!(" {link_str} "),
                Style::default().fg(link_color).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                format!(" {mode_str} "),
                Style::default()
                    .fg(mode_fg)
                    .bg(mode_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(kpi_text, Style::default().fg(Color::Gray)),
        ]))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::DarkGray))
                .title(" LIVE KPI "),
        );
        frame.render_widget(status, cols[1]);
    }

    /// Renders all 5 RingBuffer telemetry dimensions with live sparklines:
    /// CPU %, RAM %, GPU %, Disk I/O (R+W KiB/s), and Network (RX+TX KiB/s).
    pub(super) fn render_telemetry_cards(&self, frame: &mut Frame, area: Rect) {
        let cards = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(20),
                Constraint::Percentage(20),
                Constraint::Percentage(20),
                Constraint::Percentage(20),
                Constraint::Percentage(20),
            ])
            .split(area);

        let s = self.snapshot.sample;
        let hist = self.history_samples();

        let cpu_series: Vec<u64> = hist
            .iter()
            .map(|h| h.total_cpu_percent.round().clamp(0.0, 100.0) as u64)
            .collect();
        let ram_series: Vec<u64> = hist
            .iter()
            .map(|h| h.memory_load_percent.min(100) as u64)
            .collect();
        let gpu_series: Vec<u64> = hist
            .iter()
            .map(|h| h.gpu_percent.unwrap_or(0.0).round().clamp(0.0, 100.0) as u64)
            .collect();
        let disk_series: Vec<u64> = hist
            .iter()
            .map(|h| h.total_io_read_bps.saturating_add(h.total_io_write_bps) / 1024)
            .collect();
        let net_series: Vec<u64> = hist
            .iter()
            .map(|h| h.net_rx_bps.saturating_add(h.net_tx_bps) / 1024)
            .collect();

        // 01 CPU %
        let cpu_color = if s.total_cpu_percent > 80.0 {
            Color::Red
        } else {
            Color::White
        };
        render_gauge_sparkline_card(
            frame,
            cards[0],
            format!(" 01 CPU {:5.1}% ", s.total_cpu_percent),
            s.total_cpu_percent.round().clamp(0.0, 100.0) as u16,
            format!("{}p / {}t", s.process_count, s.thread_count),
            &cpu_series,
            100,
            cpu_color,
        );

        // 02 RAM %
        let ram_used_gib = s.used_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let ram_tot_gib = s.total_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let ram_color = if s.memory_load_percent >= 85 {
            Color::Red
        } else {
            Color::White
        };
        render_gauge_sparkline_card(
            frame,
            cards[1],
            format!(" 02 RAM {}% ", s.memory_load_percent),
            s.memory_load_percent.min(100) as u16,
            format!("{ram_used_gib:.1}/{ram_tot_gib:.1}G"),
            &ram_series,
            100,
            ram_color,
        );

        // 03 GPU %
        let (gpu_title, gpu_pct, gpu_label, gpu_color) = match s.gpu_percent {
            Some(pct) => {
                let mem_mib = s
                    .gpu_dedicated_used_bytes
                    .unwrap_or(0)
                    .max(s.gpu_shared_used_bytes.unwrap_or(0)) as f64
                    / (1024.0 * 1024.0);
                let col = if pct > 80.0 { Color::Red } else { Color::White };
                (
                    format!(" 03 GPU {:5.1}% ", pct),
                    pct.round().clamp(0.0, 100.0) as u16,
                    format!("VRAM {mem_mib:.0}M"),
                    col,
                )
            }
            None => (
                " 03 GPU N/A ".to_string(),
                0u16,
                "PDH off/n/a".to_string(),
                Color::DarkGray,
            ),
        };
        render_gauge_sparkline_card(
            frame,
            cards[2],
            gpu_title,
            gpu_pct,
            gpu_label,
            &gpu_series,
            100,
            gpu_color,
        );

        // 04 Disk I/O R+W
        let disk_max = disk_series.iter().copied().max().unwrap_or(1).max(64);
        render_rate_sparkline_card(
            frame,
            cards[3],
            " 04 DISK I/O ".to_string(),
            format!(
                "R:{} W:{}",
                fmt_rate(s.total_io_read_bps),
                fmt_rate(s.total_io_write_bps)
            ),
            &disk_series,
            disk_max,
            Color::Gray,
        );

        // 05 Network RX+TX
        let net_max = net_series.iter().copied().max().unwrap_or(1).max(64);
        render_rate_sparkline_card(
            frame,
            cards[4],
            " 05 NETWORK ".to_string(),
            format!("↓{} ↑{}", fmt_rate(s.net_rx_bps), fmt_rate(s.net_tx_bps)),
            &net_series,
            net_max,
            Color::Gray,
        );
    }

    pub(super) fn render_signal_ribbon(&self, frame: &mut Frame, area: Rect) {
        let s = self.snapshot.sample;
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
        let conformal_str = match s.conformal_latency {
            Some(c) => format!(
                "q_hat={:.2}ms (budget={:.1}ms, e_cusum={:.2})",
                c.conformal_upper_ms, c.budget_ms, c.e_cusum_value
            ),
            None => "q_hat=n/a".into(),
        };
        let over_budget = s
            .conformal_latency
            .map(|c| c.conformal_upper_ms > c.budget_ms)
            .unwrap_or(false);
        let ribbon = Paragraph::new(Line::from(vec![
            Span::styled(
                " ● FG ",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                fg_name,
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("  |  ", Style::default().fg(Color::DarkGray)),
            Span::styled("06 CONFORMAL ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                conformal_str,
                Style::default().fg(if over_budget {
                    Color::Red
                } else {
                    Color::White
                }),
            ),
            Span::styled("  |  ", Style::default().fg(Color::DarkGray)),
            Span::styled("uPIP-WCT ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!(
                    "{} blk / {} dlk  |  RESTRAINED {}/{}",
                    self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
                    self.snapshot.wct_dependency.deadlock_cycle_pids.len(),
                    self.enforced_restraints,
                    self.active_restraints
                ),
                Style::default().fg(if self.enforced_restraints > 0 {
                    Color::Red
                } else {
                    Color::Gray
                }),
            ),
        ]));
        frame.render_widget(ribbon, area);
    }

    pub(super) fn render_footer(&self, frame: &mut Frame, area: Rect) {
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
                Style::default().fg(Color::White),
            )),
            Line::from(Span::styled(hints, Style::default().fg(Color::DarkGray))),
        ])
        .block(
            Block::default()
                .borders(Borders::TOP)
                .border_style(Style::default().fg(Color::DarkGray)),
        );
        frame.render_widget(footer, area);
    }

    pub(super) fn render_inspect_modal(&self, frame: &mut Frame, area: Rect) {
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

#[allow(clippy::too_many_arguments)]
fn render_gauge_sparkline_card(
    frame: &mut Frame,
    area: Rect,
    title: String,
    percent: u16,
    label: String,
    series: &[u64],
    max_val: u64,
    color: Color,
) {
    let bx = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if color == Color::Red {
            Color::Red
        } else {
            Color::DarkGray
        }))
        .title(title);
    let inner = bx.inner(area);
    frame.render_widget(bx, area);
    let split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);
    frame.render_widget(
        Gauge::default()
            .gauge_style(Style::default().fg(color))
            .percent(percent)
            .label(label),
        split[0],
    );
    frame.render_widget(
        Sparkline::default()
            .data(series)
            .max(max_val)
            .style(Style::default().fg(color)),
        split[1],
    );
}

fn render_rate_sparkline_card(
    frame: &mut Frame,
    area: Rect,
    title: String,
    rate_line: String,
    series: &[u64],
    max_val: u64,
    color: Color,
) {
    let bx = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray))
        .title(title);
    let inner = bx.inner(area);
    frame.render_widget(bx, area);
    let split = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            rate_line,
            Style::default().fg(color),
        ))),
        split[0],
    );
    frame.render_widget(
        Sparkline::default()
            .data(series)
            .max(max_val)
            .style(Style::default().fg(color)),
        split[1],
    );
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
