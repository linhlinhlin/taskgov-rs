//! Double-buffered Win32 GDI `DrawOp` layout builders for `wtm gui` (`#![forbid(unsafe_code)]`).

use taskgov_core::{LatencyClass, ProcessSnapshot};
use taskgov_policy::DecisionOutcome;
use taskgov_sys::{DrawOp, Rgb};

use super::{GuiApp, GuiBackend};
use crate::format::{compact_action, fmt_mib, fmt_rate, outcome_tag, truncate_str};

const BG_MAIN: Rgb = Rgb(15, 23, 42);
const BG_CARD: Rgb = Rgb(30, 41, 59);
const BG_HEADER: Rgb = Rgb(17, 24, 39);
const BORDER_SUBTLE: Rgb = Rgb(51, 65, 85);
const GRID_LINE: Rgb = Rgb(44, 58, 79);
const TEXT_PRIMARY: Rgb = Rgb(241, 245, 249);
const TEXT_MUTED: Rgb = Rgb(148, 163, 184);
const ACCENT_GREEN: Rgb = Rgb(34, 197, 94);
const ACCENT_CYAN: Rgb = Rgb(56, 189, 248);
const ACCENT_PURPLE: Rgb = Rgb(192, 132, 252);
const ACCENT_BLUE: Rgb = Rgb(96, 165, 250);
const ACCENT_LIME: Rgb = Rgb(74, 222, 128);
const ACCENT_YELLOW: Rgb = Rgb(250, 204, 21);
const ACCENT_RED: Rgb = Rgb(248, 113, 113);
const ACCENT_MAGENTA: Rgb = Rgb(232, 121, 249);

impl GuiApp {
    pub(super) fn build_draw_ops(&self, width: i32, height: i32) -> Vec<DrawOp> {
        let mut ops = Vec::with_capacity(192);
        let pad = 10;
        let w = width.max(640);
        let h = height.max(480);

        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w,
            h,
            color: BG_MAIN,
        });
        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w,
            h: 44,
            color: BG_HEADER,
        });
        ops.push(DrawOp::Line {
            x1: 0,
            y1: 44,
            x2: w,
            y2: 44,
            color: BORDER_SUBTLE,
        });

        let s = self.snapshot.sample;
        let (link_lbl, link_col) = match &self.backend {
            GuiBackend::ServiceClient {
                connected: true, ..
            } => ("SVC IPC", ACCENT_GREEN),
            GuiBackend::ServiceClient {
                connected: false, ..
            } => ("SVC LOST", ACCENT_RED),
            GuiBackend::Standalone { .. } => ("STANDALONE", ACCENT_CYAN),
        };
        let (mode_lbl, mode_col) = if self.is_dry_run() {
            ("DRY-RUN", ACCENT_YELLOW)
        } else {
            ("ENFORCE", ACCENT_RED)
        };

        ops.push(DrawOp::Text {
            x: pad,
            y: 10,
            w: 220,
            h: 24,
            text: "TaskGov-RS v0.3 Desktop".into(),
            color: TEXT_PRIMARY,
            bold: true,
            mono: false,
        });
        ops.push(DrawOp::FillRect {
            x: 235,
            y: 10,
            w: 88,
            h: 24,
            color: link_col,
        });
        ops.push(DrawOp::Text {
            x: 243,
            y: 10,
            w: 76,
            h: 24,
            text: link_lbl.into(),
            color: BG_HEADER,
            bold: true,
            mono: false,
        });
        ops.push(DrawOp::FillRect {
            x: 331,
            y: 10,
            w: 84,
            h: 24,
            color: mode_col,
        });
        ops.push(DrawOp::Text {
            x: 340,
            y: 10,
            w: 72,
            h: 24,
            text: mode_lbl.into(),
            color: BG_HEADER,
            bold: true,
            mono: false,
        });

        let svc_mib = s.self_kpi.rss_bytes as f64 / (1024.0 * 1024.0);
        let gui_mib = self.ui_rss_bytes as f64 / (1024.0 * 1024.0);
        let kpi_str = if self.is_service_client() {
            format!(
                "Svc:{:.2}% {:.1}M + GUI:{:.1}M = {:.1}M | GDI:{} | [E] Mode [X] Restore [Q] Quit",
                s.self_kpi.cpu_percent,
                svc_mib,
                gui_mib,
                svc_mib + gui_mib,
                self.ui_gdi_objects
            )
        } else {
            format!(
                "Self:{:.2}% {:.1}M | H:{} | GDI:{} | [E] Mode [X] Restore [Q] Quit",
                s.self_kpi.cpu_percent, gui_mib, self.ui_handles, self.ui_gdi_objects
            )
        };
        ops.push(DrawOp::Text {
            x: 428,
            y: 10,
            w: w - 438,
            h: 24,
            text: kpi_str,
            color: TEXT_MUTED,
            bold: false,
            mono: true,
        });

        let cards_y = 54;
        let card_h = 148;
        let gap = 8;
        let card_w = ((w - pad * 2 - gap * 4) / 5).max(110);
        let hist = self.history();

        let cpu_vals: Vec<f64> = hist.iter().map(|x| x.total_cpu_percent as f64).collect();
        let ram_vals: Vec<f64> = hist.iter().map(|x| x.memory_load_percent as f64).collect();
        let gpu_vals: Vec<f64> = hist
            .iter()
            .map(|x| x.gpu_percent.unwrap_or(0.0) as f64)
            .collect();
        let disk_vals: Vec<f64> = hist
            .iter()
            .map(|x| (x.total_io_read_bps.saturating_add(x.total_io_write_bps)) as f64 / 1024.0)
            .collect();
        let net_vals: Vec<f64> = hist
            .iter()
            .map(|x| (x.net_rx_bps.saturating_add(x.net_tx_bps)) as f64 / 1024.0)
            .collect();

        let ram_used = s.used_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let ram_tot = s.total_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let gpu_sub = match s.gpu_percent {
            Some(p) => {
                let m = s
                    .gpu_dedicated_used_bytes
                    .unwrap_or(0)
                    .max(s.gpu_shared_used_bytes.unwrap_or(0)) as f64
                    / (1024.0 * 1024.0);
                format!("{p:.1}%  VRAM {m:.0} MiB")
            }
            None => "PDH disabled / n/a".into(),
        };
        let disk_max = disk_vals.iter().copied().fold(64.0f64, f64::max);
        let net_max = net_vals.iter().copied().fold(64.0f64, f64::max);

        draw_chart_card(
            &mut ops,
            pad,
            cards_y,
            card_w,
            card_h,
            &format!("CPU  {:5.1}%", s.total_cpu_percent),
            &format!("{} procs / {} threads", s.process_count, s.thread_count),
            &cpu_vals,
            100.0,
            if s.total_cpu_percent > 80.0 {
                ACCENT_RED
            } else {
                ACCENT_GREEN
            },
        );
        draw_chart_card(
            &mut ops,
            pad + (card_w + gap),
            cards_y,
            card_w,
            card_h,
            &format!("RAM  {}%", s.memory_load_percent),
            &format!("{ram_used:.1} / {ram_tot:.1} GiB"),
            &ram_vals,
            100.0,
            ACCENT_CYAN,
        );
        draw_chart_card(
            &mut ops,
            pad + (card_w + gap) * 2,
            cards_y,
            card_w,
            card_h,
            "GPU",
            &gpu_sub,
            &gpu_vals,
            100.0,
            ACCENT_PURPLE,
        );
        draw_chart_card(
            &mut ops,
            pad + (card_w + gap) * 3,
            cards_y,
            card_w,
            card_h,
            "Disk I/O",
            &format!(
                "R:{}  W:{}",
                fmt_rate(s.total_io_read_bps),
                fmt_rate(s.total_io_write_bps)
            ),
            &disk_vals,
            disk_max,
            ACCENT_BLUE,
        );
        draw_chart_card(
            &mut ops,
            pad + (card_w + gap) * 4,
            cards_y,
            card_w,
            card_h,
            "Network",
            &format!(
                "RX:{}  TX:{}",
                fmt_rate(s.net_rx_bps),
                fmt_rate(s.net_tx_bps)
            ),
            &net_vals,
            net_max,
            ACCENT_LIME,
        );

        let sig_y = cards_y + card_h + 8;
        ops.push(DrawOp::FillRect {
            x: pad,
            y: sig_y,
            w: w - pad * 2,
            h: 26,
            color: BG_CARD,
        });
        ops.push(DrawOp::StrokeRect {
            x: pad,
            y: sig_y,
            w: w - pad * 2,
            h: 26,
            color: BORDER_SUBTLE,
        });
        let fg_label = s
            .foreground_pid
            .and_then(|pid| {
                self.snapshot
                    .processes
                    .iter()
                    .find(|p| p.identity.pid == pid)
                    .map(|p| format!("{} ({pid})", p.name))
            })
            .unwrap_or_else(|| "-".into());
        let conf_str = s
            .conformal_latency
            .map(|c| {
                format!(
                    "q_hat={:.2}ms (budget={:.1}ms, e_cusum={:.2})",
                    c.conformal_upper_ms, c.budget_ms, c.e_cusum_value
                )
            })
            .unwrap_or_else(|| "q_hat=n/a".into());
        ops.push(DrawOp::Text {
            x: pad + 10,
            y: sig_y + 2,
            w: w - pad * 2 - 20,
            h: 22,
            text: format!(
                "FG: {fg_label}  |  Conformal: {conf_str}  |  uPIP-WCT: {} blk / {} dlk  |  Restrained: {}/{}",
                self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
                self.snapshot.wct_dependency.deadlock_cycle_pids.len(),
                self.enforced_restraints,
                self.active_restraints
            ),
            color: ACCENT_CYAN,
            bold: false,
            mono: true,
        });

        let lower_y = sig_y + 34;
        let footer_h = 26;
        let avail_h = (h - lower_y - footer_h - pad).max(160);
        let proc_h = (avail_h * 64) / 100;
        let log_y = lower_y + proc_h + 8;
        let log_h = (avail_h - proc_h - 8).max(70);

        self.draw_process_panel(&mut ops, pad, lower_y, w - pad * 2, proc_h);
        self.draw_audit_panel(&mut ops, pad, log_y, w - pad * 2, log_h);

        ops.push(DrawOp::Text {
            x: pad,
            y: h - footer_h,
            w: w - pad * 2,
            h: 20,
            text: self.toast.clone(),
            color: ACCENT_YELLOW,
            bold: false,
            mono: true,
        });

        ops
    }

    fn draw_process_panel(&self, ops: &mut Vec<DrawOp>, x: i32, y: i32, w: i32, h: i32) {
        ops.push(DrawOp::FillRect {
            x,
            y,
            w,
            h,
            color: BG_CARD,
        });
        ops.push(DrawOp::StrokeRect {
            x,
            y,
            w,
            h,
            color: BORDER_SUBTLE,
        });
        ops.push(DrawOp::Text {
            x: x + 10,
            y: y + 4,
            w: w - 20,
            h: 20,
            text: format!(
                "{:>6}  {:<24} {:>6} {:>10} {:>7} {:>7} {:>5} {:>11}  {:<12}",
                "PID", "PROCESS", "CPU%", "RSS", "PF/s", "HANDLES", "THR", "I/O R+W", "WINLAVD"
            ),
            color: ACCENT_CYAN,
            bold: true,
            mono: true,
        });
        ops.push(DrawOp::Line {
            x1: x + 6,
            y1: y + 25,
            x2: x + w - 6,
            y2: y + 25,
            color: BORDER_SUBTLE,
        });

        let mut sorted: Vec<&ProcessSnapshot> = self.snapshot.processes.iter().collect();
        sorted.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
        });

        let row_h = 18;
        let max_rows = ((h - 32) / row_h).max(1) as usize;
        for (i, p) in sorted.into_iter().take(max_rows).enumerate() {
            let ry = y + 28 + (i as i32) * row_h;
            let color = if p.is_foreground {
                ACCENT_MAGENTA
            } else if p.cpu_percent >= 20.0 {
                ACCENT_RED
            } else if p.lavd.class == LatencyClass::LatencyCritical {
                ACCENT_GREEN
            } else {
                TEXT_PRIMARY
            };
            let lavd_tag = match p.lavd.class {
                LatencyClass::LatencyCritical => {
                    format!("LC({:.0})", p.lavd.latency_criticality_score)
                }
                LatencyClass::BatchHog => format!("HOG({:.0})", p.lavd.latency_criticality_score),
                LatencyClass::Mixed => format!("MIX({:.0})", p.lavd.latency_criticality_score),
                LatencyClass::Idle => "-".into(),
            };
            let name = if p.is_foreground {
                format!("*{}", truncate_str(&p.name, 23))
            } else {
                truncate_str(&p.name, 24)
            };
            ops.push(DrawOp::Text {
                x: x + 10,
                y: ry,
                w: w - 20,
                h: row_h,
                text: format!(
                    "{:>6}  {:<24} {:>5.1}% {:>10} {:>7.0} {:>7} {:>5} {:>11}  {:<12}",
                    p.identity.pid,
                    name,
                    p.cpu_percent,
                    fmt_mib(p.working_set_bytes),
                    p.page_fault_rate_per_sec,
                    p.handle_count,
                    p.thread_count,
                    fmt_rate(
                        p.io_read_bytes_per_sec
                            .saturating_add(p.io_write_bytes_per_sec)
                    ),
                    lavd_tag
                ),
                color,
                bold: false,
                mono: true,
            });
        }
    }

    fn draw_audit_panel(&self, ops: &mut Vec<DrawOp>, x: i32, y: i32, w: i32, h: i32) {
        ops.push(DrawOp::FillRect {
            x,
            y,
            w,
            h,
            color: BG_CARD,
        });
        ops.push(DrawOp::StrokeRect {
            x,
            y,
            w,
            h,
            color: BORDER_SUBTLE,
        });
        ops.push(DrawOp::Text {
            x: x + 10,
            y: y + 4,
            w: w - 20,
            h: 20,
            text: "Governor Decision Audit Log".into(),
            color: ACCENT_CYAN,
            bold: true,
            mono: false,
        });
        ops.push(DrawOp::Line {
            x1: x + 6,
            y1: y + 25,
            x2: x + w - 6,
            y2: y + 25,
            color: BORDER_SUBTLE,
        });

        let decisions = self.decisions();
        if decisions.is_empty() {
            ops.push(DrawOp::Text {
                x: x + 10,
                y: y + 30,
                w: w - 20,
                h: 20,
                text: "No governor interventions triggered yet (system load within thresholds)."
                    .into(),
                color: TEXT_MUTED,
                bold: false,
                mono: true,
            });
            return;
        }
        let row_h = 18;
        let max_rows = ((h - 32) / row_h).max(1) as usize;
        for (i, d) in decisions.iter().take(max_rows).enumerate() {
            let col = match d.outcome {
                DecisionOutcome::Applied => ACCENT_GREEN,
                DecisionOutcome::DryRunLogged => ACCENT_YELLOW,
                DecisionOutcome::DiagnosticOnly => ACCENT_MAGENTA,
                DecisionOutcome::Failed(_) => ACCENT_RED,
                _ => TEXT_MUTED,
            };
            let pid_s = d
                .pid
                .map(|p| format!("PID {p}"))
                .unwrap_or_else(|| "SYS".into());
            ops.push(DrawOp::Text {
                x: x + 10,
                y: y + 28 + (i as i32) * row_h,
                w: w - 20,
                h: row_h,
                text: format!(
                    "[{}] {} ({pid_s}) -> {}",
                    outcome_tag(&d.outcome),
                    d.process_name,
                    compact_action(&d.action)
                ),
                color: col,
                bold: false,
                mono: true,
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_chart_card(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    title: &str,
    subtitle: &str,
    values: &[f64],
    max_val: f64,
    accent: Rgb,
) {
    ops.push(DrawOp::FillRect {
        x,
        y,
        w,
        h,
        color: BG_CARD,
    });
    ops.push(DrawOp::StrokeRect {
        x,
        y,
        w,
        h,
        color: BORDER_SUBTLE,
    });
    ops.push(DrawOp::Text {
        x: x + 8,
        y: y + 6,
        w: w - 16,
        h: 18,
        text: title.to_string(),
        color: accent,
        bold: true,
        mono: false,
    });
    ops.push(DrawOp::Text {
        x: x + 8,
        y: y + 24,
        w: w - 16,
        h: 16,
        text: subtitle.to_string(),
        color: TEXT_MUTED,
        bold: false,
        mono: true,
    });

    let plot_x = x + 8;
    let plot_y = y + 46;
    let plot_w = (w - 16).max(20);
    let plot_h = (h - 54).max(20);

    ops.push(DrawOp::FillRect {
        x: plot_x,
        y: plot_y,
        w: plot_w,
        h: plot_h,
        color: BG_HEADER,
    });
    for q in 1..=3 {
        let gy = plot_y + (plot_h * q) / 4;
        ops.push(DrawOp::Line {
            x1: plot_x,
            y1: gy,
            x2: plot_x + plot_w,
            y2: gy,
            color: GRID_LINE,
        });
    }

    if values.len() >= 2 {
        let denom = max_val.max(1e-6);
        let n = values.len();
        let pts: Vec<(i32, i32)> = values
            .iter()
            .enumerate()
            .map(|(idx, &v)| {
                let frac_x = idx as f64 / (n - 1).max(1) as f64;
                let frac_y = (v / denom).clamp(0.0, 1.0);
                let px = plot_x + (frac_x * (plot_w - 2) as f64).round() as i32 + 1;
                let py = plot_y + plot_h - 2 - (frac_y * (plot_h - 4) as f64).round() as i32;
                (px, py)
            })
            .collect();
        ops.push(DrawOp::Polyline {
            points: pts,
            color: accent,
            width: 2,
        });
    }
}
