//! Secondary desktop views (`Performance`, `Activity`, `Diagnostics`) for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Separated from [`super::draw`] so every Rust source file stays well below the 900 LOC gate,
//! supporting both Light & Dark OKLCH themes and bilingual VI/EN localization.

use taskgov_policy::DecisionOutcome;
use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_line_chart, push_text};
use super::i18n::{outcome_label, plain_action, strings, Locale};
use super::icons::draw_chevron_right;
use super::theme::{HitRect, HitTarget};
use super::GuiApp;
use crate::format::fmt_rate;

impl GuiApp {
    pub(super) fn draw_performance_view(
        &self,
        ops: &mut Vec<DrawOp>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let s = self.snapshot.sample;
        let hist = self.history_samples();
        let gap = 12;
        let per_core_h = if !self.snapshot.per_core_cpu_percent.is_empty() {
            72
        } else {
            0
        };
        if per_core_h > 0 {
            self.draw_per_core_strip(ops, x, y, w, per_core_h);
        }
        let charts_y = y + if per_core_h > 0 { per_core_h + gap } else { 0 };
        let charts_h = (h - (charts_y - y)).max(360);
        let col_w = (w - gap) / 2;
        let row_h = ((charts_h - gap * 2) / 3).max(114);

        let cpu_v: Vec<f64> = hist.iter().map(|v| v.total_cpu_percent as f64).collect();
        let ram_v: Vec<f64> = hist.iter().map(|v| v.memory_load_percent as f64).collect();
        let gpu_v: Vec<f64> = if s.gpu_percent.is_some() {
            hist.iter()
                .map(|v| v.gpu_percent.unwrap_or(0.0) as f64)
                .collect()
        } else {
            Vec::new()
        };
        let disk_v: Vec<f64> = hist
            .iter()
            .map(|v| v.total_io_read_bps.saturating_add(v.total_io_write_bps) as f64 / 1024.0)
            .collect();
        let net_v: Vec<f64> = hist
            .iter()
            .map(|v| v.net_rx_bps.saturating_add(v.net_tx_bps) as f64 / 1024.0)
            .collect();

        let ram_used = s.used_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let ram_tot = s.total_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let disk_max = disk_v.iter().copied().fold(64.0f64, f64::max);
        let net_max = net_v.iter().copied().fold(32.0f64, f64::max);

        let ts = self.snapshot.thread_states;
        let cpu_sub = match self.prefs.locale {
            Locale::Vi => format!(
                "{} tiến trình • {} luồng ({} chạy, {} chờ khóa)",
                s.process_count, s.thread_count, ts.running, ts.waiting_sync
            ),
            Locale::En => format!(
                "{} procs • {} threads ({} run, {} sync-wait)",
                s.process_count, s.thread_count, ts.running, ts.waiting_sync
            ),
        };
        let ram_sub = match self.prefs.locale {
            Locale::Vi => format!("Đang dùng {ram_used:.1} GB / {ram_tot:.1} GB"),
            Locale::En => format!("{ram_used:.1} GB used of {ram_tot:.1} GB"),
        };

        draw_line_chart(
            ops,
            &pal,
            x,
            charts_y,
            col_w,
            row_h,
            t.metric_cpu,
            &format!("{:.1}%", s.total_cpu_percent),
            &cpu_sub,
            &cpu_v,
            100.0,
            Some(80.0),
            "%",
            self.cursor_pos,
        );
        draw_line_chart(
            ops,
            &pal,
            x + col_w + gap,
            charts_y,
            w - col_w - gap,
            row_h,
            t.metric_memory,
            &format!("{}%", s.memory_load_percent),
            &ram_sub,
            &ram_v,
            100.0,
            Some(85.0),
            "%",
            self.cursor_pos,
        );

        let y1 = charts_y + row_h + gap;
        let gpu_sub = match s.gpu_percent {
            Some(_) => {
                let m = s
                    .gpu_dedicated_used_bytes
                    .unwrap_or(0)
                    .max(s.gpu_shared_used_bytes.unwrap_or(0)) as f64
                    / (1024.0 * 1024.0);
                let eng_txt: String = self
                    .snapshot
                    .gpu_engines
                    .iter()
                    .take(2)
                    .map(|e| format!("{} {:.0}%", e.name, e.utilization_percent))
                    .collect::<Vec<_>>()
                    .join(" · ");
                if eng_txt.is_empty() {
                    match self.prefs.locale {
                        Locale::Vi => format!("{m:.0} MiB bộ nhớ đồ họa"),
                        Locale::En => format!("{m:.0} MiB graphics memory"),
                    }
                } else {
                    format!("{m:.0} MiB  •  {eng_txt}")
                }
            }
            None => t.no_gpu_counter.into(),
        };
        draw_line_chart(
            ops,
            &pal,
            x,
            y1,
            col_w,
            row_h,
            t.metric_gpu,
            &s.gpu_percent
                .map(|p| format!("{p:.1}%"))
                .unwrap_or_else(|| "—".into()),
            &gpu_sub,
            &gpu_v,
            100.0,
            Some(80.0),
            "%",
            self.cursor_pos,
        );
        draw_line_chart(
            ops,
            &pal,
            x + col_w + gap,
            y1,
            w - col_w - gap,
            row_h,
            t.metric_disk,
            &fmt_rate(s.total_io_read_bps.saturating_add(s.total_io_write_bps)),
            &format!(
                "{} {}   {} {}",
                t.read_lbl,
                fmt_rate(s.total_io_read_bps),
                t.write_lbl,
                fmt_rate(s.total_io_write_bps)
            ),
            &disk_v,
            disk_max,
            None,
            "KiB/s",
            self.cursor_pos,
        );

        let y2 = y1 + row_h + gap;
        draw_line_chart(
            ops,
            &pal,
            x,
            y2,
            w,
            (h - (y2 - y)).max(120),
            t.metric_network,
            &fmt_rate(s.net_rx_bps.saturating_add(s.net_tx_bps)),
            &format!(
                "{} {}   {} {}",
                t.download_lbl,
                fmt_rate(s.net_rx_bps),
                t.upload_lbl,
                fmt_rate(s.net_tx_bps)
            ),
            &net_v,
            net_max,
            None,
            "KiB/s",
            self.cursor_pos,
        );
    }

    pub(super) fn draw_activity_view(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let decisions = self.decisions();
        if decisions.is_empty() {
            push_text(
                ops,
                x,
                y + 40,
                w,
                24,
                t.activity_empty_title,
                pal.ink_primary,
                true,
                false,
                FontTier::Body,
                false,
            );
            push_text(
                ops,
                x,
                y + 68,
                w,
                20,
                t.activity_empty_desc,
                pal.ink_muted,
                false,
                false,
                FontTier::Body,
                false,
            );
            return;
        }

        push_text(
            ops,
            x,
            y,
            w,
            18,
            t.activity_click_hint,
            pal.ink_muted,
            false,
            false,
            FontTier::Small,
            false,
        );
        let list_y = y + 26;
        let row_h = 46;
        let max_rows = ((h - 26) / row_h).max(1) as usize;
        for (i, d) in decisions.iter().take(max_rows).enumerate() {
            let ry = list_y + (i as i32) * row_h;
            let hovered = d.pid.is_some_and(|pid| {
                self.hovered_target == Some(HitTarget::InspectRow { row: i, pid })
            });
            if hovered {
                ops.push(DrawOp::RoundRect {
                    x,
                    y: ry,
                    w,
                    h: row_h - 2,
                    radius: 6,
                    fill: Some(pal.bg_hover),
                    stroke: None,
                });
            }
            if let Some(pid) = d.pid {
                hits.push(HitRect {
                    x,
                    y: ry,
                    w,
                    h: row_h - 2,
                    target: HitTarget::InspectRow { row: i, pid },
                });
            }
            let tag = outcome_label(&d.outcome, self.prefs.locale);
            let col = match d.outcome {
                DecisionOutcome::Applied | DecisionOutcome::Failed(_) => pal.signal_red,
                DecisionOutcome::DryRunLogged => pal.ink_secondary,
                _ => pal.ink_muted,
            };
            push_text(
                ops,
                x + 8,
                ry + 4,
                w - 140,
                20,
                &format!(
                    "{} — {}",
                    d.process_name,
                    plain_action(&d.action, self.prefs.locale)
                ),
                pal.ink_primary,
                false,
                false,
                FontTier::Body,
                false,
            );
            let pid_lbl = d
                .pid
                .map(|p| format!("PID {p}"))
                .unwrap_or_else(|| t.system_lbl.into());
            push_text(
                ops,
                x + 8,
                ry + 24,
                w - 140,
                16,
                &pid_lbl,
                pal.ink_muted,
                false,
                true,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                x + w - 124,
                ry + 12,
                96,
                18,
                tag,
                col,
                false,
                false,
                FontTier::Small,
                true,
            );
            if d.pid.is_some() {
                draw_chevron_right(
                    ops,
                    x + w - 12,
                    ry + row_h / 2 - 1,
                    if hovered {
                        pal.ink_primary
                    } else {
                        pal.ink_muted
                    },
                );
            }
            ops.push(DrawOp::Line {
                x1: x,
                y1: ry + row_h - 1,
                x2: x + w,
                y2: ry + row_h - 1,
                color: pal.border_subtle,
            });
        }
    }
}
