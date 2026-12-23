//! Top rail, 5-dimension dot-matrix Bento telemetry cards, and Conformal Governor strip for
//! `wtm gui` (`#![forbid(unsafe_code)]`).
//!
//! Lower operational panels (`07 LIVE PROCESSES` and `08 DECISION TIMELINE`) live in
//! [`super::panels`] so every module stays cleanly modular and well under the 900 LOC gate.

use taskgov_sys::{DrawOp, FontTier, Rgb};

use super::dotmatrix::{
    draw_conformal_ruler, draw_dot_dual_trace, draw_dot_ecg_waveform, draw_dot_equalizer,
    draw_dot_peak_trace, draw_dot_ring_gauge, draw_dot_text,
};
use super::theme::{
    HitRect, HitTarget, BG_CANVAS, BG_CARD, BG_INSET, BORDER_HAIR, BORDER_STRONG, DOT_DIM,
    INK_MUTED, INK_ON_ACCENT, INK_PRIMARY, INK_SECONDARY, SIGNAL_RED,
};
use super::{GuiApp, GuiBackend};
use crate::format::{fmt_rate, truncate_str};

impl GuiApp {
    pub(super) fn build_frame(&self, width: i32, height: i32) -> (Vec<DrawOp>, Vec<HitRect>) {
        let mut ops = Vec::with_capacity(1400);
        let mut hits = Vec::with_capacity(48);
        let pad = 16;
        let gap = 12;
        let w = width.max(920);
        let h = height.max(620);

        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w,
            h,
            color: BG_CANVAS,
        });

        self.draw_top_rail(&mut ops, &mut hits, pad, 12, w - pad * 2);

        let cards_y = 58;
        let card_h = 204;
        self.draw_telemetry_bento(&mut ops, pad, cards_y, w - pad * 2, card_h, gap);

        let gov_y = cards_y + card_h + gap;
        let gov_h = 72;
        self.draw_governor_strip(&mut ops, pad, gov_y, w - pad * 2, gov_h);

        let lower_y = gov_y + gov_h + gap;
        let footer_h = 26;
        let lower_h = (h - lower_y - footer_h - 8).max(200);
        let proc_w = ((w - pad * 2 - gap) * 64) / 100;
        let audit_x = pad + proc_w + gap;
        let audit_w = (w - pad * 2 - gap) - proc_w;

        self.draw_process_card(&mut ops, &mut hits, pad, lower_y, proc_w, lower_h);
        self.draw_audit_card(&mut ops, audit_x, lower_y, audit_w, lower_h);

        push_text(
            &mut ops,
            pad,
            h - footer_h,
            (w - pad * 2) * 58 / 100,
            20,
            &self.toast,
            INK_SECONDARY,
            false,
            true,
            FontTier::Small,
            false,
        );
        push_text(
            &mut ops,
            pad + (w - pad * 2) * 58 / 100,
            h - footer_h,
            (w - pad * 2) * 42 / 100,
            20,
            "[E] Mode   [X] Restore   [Space] Pause   [↑/↓] Scroll   [Q] Quit",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            true,
        );

        (ops, hits)
    }

    fn draw_top_rail(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        x: i32,
        y: i32,
        w: i32,
    ) {
        draw_dot_text(ops, x + 2, y + 6, "TASKGOV", 3, 1, INK_PRIMARY);

        let (link_lbl, is_live) = match &self.backend {
            GuiBackend::ServiceClient {
                connected: true, ..
            } => ("SVC IPC", true),
            GuiBackend::ServiceClient {
                connected: false, ..
            } => ("IPC LOST", false),
            GuiBackend::Standalone { .. } => ("STANDALONE", true),
        };
        let pill_x = x + 148;
        ops.push(DrawOp::Circle {
            cx: pill_x,
            cy: y + 16,
            r: 4,
            fill: Some(if is_live && !self.paused {
                SIGNAL_RED
            } else {
                DOT_DIM
            }),
            stroke: None,
        });
        push_text(
            ops,
            pill_x + 10,
            y + 6,
            132,
            20,
            &format!("{link_lbl} · v0.3"),
            INK_SECONDARY,
            false,
            true,
            FontTier::Small,
            false,
        );

        let btn_h = 28;
        let btn_y = y + 2;
        let pause_w = 78;
        let restore_w = 88;
        let mode_w = 98;
        let pause_x = x + w - pause_w;
        let restore_x = pause_x - 8 - restore_w;
        let mode_x = restore_x - 8 - mode_w;

        let is_enforce = !self.is_dry_run();
        draw_pill_button(
            ops,
            hits,
            mode_x,
            btn_y,
            mode_w,
            btn_h,
            if is_enforce { "ENFORCE" } else { "DRY-RUN" },
            if is_enforce { SIGNAL_RED } else { BG_INSET },
            if is_enforce {
                SIGNAL_RED
            } else {
                BORDER_STRONG
            },
            if is_enforce {
                INK_ON_ACCENT
            } else {
                INK_PRIMARY
            },
            HitTarget::ToggleMode,
        );
        draw_pill_button(
            ops,
            hits,
            restore_x,
            btn_y,
            restore_w,
            btn_h,
            "RESTORE",
            BG_CARD,
            BORDER_HAIR,
            INK_SECONDARY,
            HitTarget::RestoreAll,
        );
        draw_pill_button(
            ops,
            hits,
            pause_x,
            btn_y,
            pause_w,
            btn_h,
            if self.paused { "RESUME" } else { "PAUSE" },
            if self.paused { BG_INSET } else { BG_CARD },
            if self.paused {
                BORDER_STRONG
            } else {
                BORDER_HAIR
            },
            if self.paused {
                INK_PRIMARY
            } else {
                INK_SECONDARY
            },
            HitTarget::TogglePause,
        );

        let s = self.snapshot.sample;
        let svc_mib = s.self_kpi.rss_bytes as f64 / (1024.0 * 1024.0);
        let gui_mib = self.ui_rss_bytes as f64 / (1024.0 * 1024.0);
        let kpi_text = if self.is_service_client() {
            format!(
                "SVC {:.2}% · {:.1}M + GUI {:.1}M = {:.1}M  |  GDI {}",
                s.self_kpi.cpu_percent,
                svc_mib,
                gui_mib,
                svc_mib + gui_mib,
                self.ui_gdi_objects
            )
        } else {
            format!(
                "SELF {:.2}% · {:.1}M  |  H {}  |  GDI {}",
                s.self_kpi.cpu_percent, gui_mib, self.ui_handles, self.ui_gdi_objects
            )
        };
        let kpi_x = pill_x + 148;
        let kpi_w = (mode_x - 16 - kpi_x).max(80);
        push_text(
            ops,
            kpi_x,
            y + 6,
            kpi_w,
            20,
            &kpi_text,
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            true,
        );
    }

    fn draw_telemetry_bento(
        &self,
        ops: &mut Vec<DrawOp>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        gap: i32,
    ) {
        let card_w = (w - gap * 4) / 5;
        let s = self.snapshot.sample;
        let hist = self.history();

        let cpu_vals: Vec<f64> = hist.iter().map(|v| v.total_cpu_percent as f64).collect();
        let gpu_vals: Vec<f64> = hist
            .iter()
            .map(|v| v.gpu_percent.unwrap_or(0.0) as f64)
            .collect();
        let disk_vals: Vec<f64> = hist
            .iter()
            .map(|v| v.total_io_read_bps.saturating_add(v.total_io_write_bps) as f64 / 1024.0)
            .collect();
        let rx_vals: Vec<f64> = hist.iter().map(|v| v.net_rx_bps as f64 / 1024.0).collect();
        let tx_vals: Vec<f64> = hist.iter().map(|v| v.net_tx_bps as f64 / 1024.0).collect();

        let disk_max = disk_vals.iter().copied().fold(64.0f64, f64::max);
        let net_max = rx_vals
            .iter()
            .chain(tx_vals.iter())
            .copied()
            .fold(32.0f64, f64::max);

        // 01 CPU LOAD
        let c0 = x;
        draw_card_frame(
            ops,
            c0,
            y,
            card_w,
            h,
            "01 CPU LOAD",
            s.total_cpu_percent >= 80.0,
        );
        draw_dot_text(
            ops,
            c0 + 16,
            y + 38,
            &format!("{:.1}%", s.total_cpu_percent),
            4,
            1,
            if s.total_cpu_percent >= 80.0 {
                SIGNAL_RED
            } else {
                INK_PRIMARY
            },
        );
        draw_dot_equalizer(ops, c0 + 12, y + 76, card_w - 24, 92, &cpu_vals, 100.0);
        push_text(
            ops,
            c0 + 16,
            y + h - 28,
            card_w - 32,
            18,
            &format!("{} PROCS · {} THREADS", s.process_count, s.thread_count),
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );

        // 02 MEMORY
        let c1 = x + (card_w + gap);
        draw_card_frame(
            ops,
            c1,
            y,
            card_w,
            h,
            "02 MEMORY",
            s.memory_load_percent >= 85,
        );
        let ring_r = ((card_w.min(180)) / 4).clamp(38, 46);
        let ring_cx = c1 + ring_r + 18;
        let ring_cy = y + 104;
        draw_dot_ring_gauge(
            ops,
            ring_cx,
            ring_cy,
            ring_r,
            s.memory_load_percent,
            &format!("{}%", s.memory_load_percent),
        );
        let ram_used = s.used_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let ram_tot = s.total_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let meta_x = ring_cx + ring_r + 14;
        let meta_w = (c1 + card_w - 12 - meta_x).max(52);
        push_text(
            ops,
            meta_x,
            y + 68,
            meta_w,
            16,
            "USED",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );
        push_text(
            ops,
            meta_x,
            y + 84,
            meta_w,
            20,
            &format!("{ram_used:.1}G"),
            INK_PRIMARY,
            true,
            true,
            FontTier::Body,
            false,
        );
        push_text(
            ops,
            meta_x,
            y + 114,
            meta_w,
            16,
            "TOTAL",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );
        push_text(
            ops,
            meta_x,
            y + 130,
            meta_w,
            20,
            &format!("{ram_tot:.1}G"),
            INK_SECONDARY,
            false,
            true,
            FontTier::Body,
            false,
        );
        push_text(
            ops,
            c1 + 16,
            y + h - 28,
            card_w - 32,
            18,
            "SMARTTRIM v2 · REFAULT GUARD",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );

        // 03 GPU ENGINE
        let c2 = x + (card_w + gap) * 2;
        let gpu_pct = s.gpu_percent.unwrap_or(0.0);
        draw_card_frame(ops, c2, y, card_w, h, "03 GPU ENGINE", gpu_pct >= 80.0);
        let gpu_hero = match s.gpu_percent {
            Some(p) => format!("{p:.1}%"),
            None => "N/A".into(),
        };
        draw_dot_text(
            ops,
            c2 + 16,
            y + 38,
            &gpu_hero,
            4,
            1,
            if gpu_pct >= 80.0 {
                SIGNAL_RED
            } else {
                INK_PRIMARY
            },
        );
        draw_dot_ecg_waveform(
            ops,
            c2 + 12,
            y + 76,
            card_w - 24,
            92,
            &gpu_vals,
            s.gpu_percent.is_some(),
        );
        let gpu_foot = match s.gpu_percent {
            Some(_) => {
                let vram = s
                    .gpu_dedicated_used_bytes
                    .unwrap_or(0)
                    .max(s.gpu_shared_used_bytes.unwrap_or(0)) as f64
                    / (1024.0 * 1024.0);
                format!("VRAM {vram:.0} MiB · PDH LIVE")
            }
            None => "PDH DISABLED / N/A".into(),
        };
        push_text(
            ops,
            c2 + 16,
            y + h - 28,
            card_w - 32,
            18,
            &gpu_foot,
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );

        // 04 DISK I/O
        let c3 = x + (card_w + gap) * 3;
        let total_io = s.total_io_read_bps.saturating_add(s.total_io_write_bps);
        draw_card_frame(
            ops,
            c3,
            y,
            card_w,
            h,
            "04 DISK I/O",
            total_io >= 150 * 1024 * 1024,
        );
        draw_dot_text(
            ops,
            c3 + 16,
            y + 38,
            &compact_dot_rate(total_io),
            4,
            1,
            INK_PRIMARY,
        );
        draw_dot_peak_trace(ops, c3 + 12, y + 76, card_w - 24, 92, &disk_vals, disk_max);
        push_text(
            ops,
            c3 + 16,
            y + h - 28,
            card_w - 32,
            18,
            &format!(
                "R {}  ·  W {}",
                fmt_rate(s.total_io_read_bps),
                fmt_rate(s.total_io_write_bps)
            ),
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );

        // 05 NETWORK
        let c4 = x + (card_w + gap) * 4;
        let last_w = w - (card_w + gap) * 4;
        let total_net = s.net_rx_bps.saturating_add(s.net_tx_bps);
        draw_card_frame(ops, c4, y, last_w, h, "05 NETWORK", false);
        draw_dot_text(
            ops,
            c4 + 16,
            y + 38,
            &compact_dot_rate(total_net),
            4,
            1,
            INK_PRIMARY,
        );
        draw_dot_dual_trace(
            ops,
            c4 + 12,
            y + 76,
            last_w - 24,
            92,
            &rx_vals,
            &tx_vals,
            net_max,
        );
        push_text(
            ops,
            c4 + 16,
            y + h - 28,
            last_w - 32,
            18,
            &format!(
                "RX {}  ·  TX {}",
                fmt_rate(s.net_rx_bps),
                fmt_rate(s.net_tx_bps)
            ),
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );
    }

    fn draw_governor_strip(&self, ops: &mut Vec<DrawOp>, x: i32, y: i32, w: i32, h: i32) {
        let s = self.snapshot.sample;
        let (q_hat, budget, cusum) = s
            .conformal_latency
            .map(|c| (c.conformal_upper_ms, c.budget_ms, c.e_cusum_value))
            .unwrap_or((0.0, 5.0, 0.0));
        let over_budget = q_hat > budget;

        ops.push(DrawOp::RoundRect {
            x,
            y,
            w,
            h,
            radius: 14,
            fill: Some(BG_CARD),
            stroke: Some(if over_budget { SIGNAL_RED } else { BORDER_HAIR }),
        });

        push_text(
            ops,
            x + 16,
            y + 10,
            240,
            16,
            "06 CONFORMAL LATENCY GATE",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );
        let ruler_w = (w * 28 / 100).clamp(180, 340);
        draw_conformal_ruler(ops, x + 16, y + 34, ruler_w, q_hat, budget);

        let stat_x = x + 28 + ruler_w;
        push_text(
            ops,
            stat_x,
            y + 12,
            250,
            18,
            &format!("q_hat {q_hat:.2} ms / budget {budget:.1} ms"),
            if over_budget { SIGNAL_RED } else { INK_PRIMARY },
            true,
            true,
            FontTier::Body,
            false,
        );
        push_text(
            ops,
            stat_x,
            y + 38,
            250,
            18,
            &format!(
                "e-CUSUM {cusum:.2}  ·  uPIP {} blk / {} dlk",
                self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
                self.snapshot.wct_dependency.deadlock_cycle_pids.len()
            ),
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );

        let right_x = (stat_x + 264).min(x + w - 260);
        let right_w = (x + w - 16 - right_x).max(160);
        let fg_label = s
            .foreground_pid
            .and_then(|pid| {
                self.snapshot
                    .processes
                    .iter()
                    .find(|p| p.identity.pid == pid)
                    .map(|p| format!("{} ({pid})", truncate_str(&p.name, 22)))
            })
            .unwrap_or_else(|| "none".into());
        ops.push(DrawOp::Circle {
            cx: right_x + 6,
            cy: y + 21,
            r: 4,
            fill: Some(SIGNAL_RED),
            stroke: None,
        });
        push_text(
            ops,
            right_x + 16,
            y + 12,
            right_w - 16,
            18,
            &format!("FG  {fg_label}"),
            INK_PRIMARY,
            true,
            true,
            FontTier::Body,
            false,
        );
        push_text(
            ops,
            right_x + 16,
            y + 38,
            right_w - 16,
            18,
            &format!(
                "RESTRAINED  {} enforced / {} active",
                self.enforced_restraints, self.active_restraints
            ),
            if self.enforced_restraints > 0 {
                SIGNAL_RED
            } else {
                INK_MUTED
            },
            false,
            true,
            FontTier::Small,
            false,
        );
    }
}

fn draw_card_frame(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    title: &str,
    alert: bool,
) {
    ops.push(DrawOp::RoundRect {
        x,
        y,
        w,
        h,
        radius: 14,
        fill: Some(BG_CARD),
        stroke: Some(if alert { SIGNAL_RED } else { BORDER_HAIR }),
    });
    push_text(
        ops,
        x + 16,
        y + 12,
        w - 44,
        18,
        title,
        INK_MUTED,
        false,
        true,
        FontTier::Small,
        false,
    );
    ops.push(DrawOp::Circle {
        cx: x + w - 18,
        cy: y + 21,
        r: 3,
        fill: Some(if alert { SIGNAL_RED } else { DOT_DIM }),
        stroke: None,
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_pill_button(
    ops: &mut Vec<DrawOp>,
    hits: &mut Vec<HitRect>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    label: &str,
    fill: Rgb,
    stroke: Rgb,
    text_color: Rgb,
    target: HitTarget,
) {
    ops.push(DrawOp::RoundRect {
        x,
        y,
        w,
        h,
        radius: 7,
        fill: Some(fill),
        stroke: Some(stroke),
    });
    let pad = ((w - (label.len() as i32 * 7)) / 2).max(4);
    push_text(
        ops,
        x + pad,
        y + 1,
        (w - pad * 2).max(16),
        h - 2,
        label,
        text_color,
        true,
        true,
        FontTier::Small,
        false,
    );
    hits.push(HitRect { x, y, w, h, target });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn push_text(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    text: &str,
    color: Rgb,
    bold: bool,
    mono: bool,
    size: FontTier,
    align_right: bool,
) {
    ops.push(DrawOp::Text {
        x,
        y,
        w,
        h,
        text: text.to_string(),
        color,
        bold,
        mono,
        size,
        align_right,
    });
}

fn compact_dot_rate(bps: u64) -> String {
    if bps >= 1024 * 1024 * 1024 {
        format!("{:.1}G", bps as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bps >= 1024 * 1024 {
        format!("{:.1}M", bps as f64 / (1024.0 * 1024.0))
    } else if bps >= 1024 {
        format!("{:.0}K", bps as f64 / 1024.0)
    } else {
        format!("{bps}B")
    }
}
