//! Secondary desktop views (`Performance`, `Activity`, `Diagnostics`) for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Separated from [`super::draw`] so every Rust source file stays well below the 900 LOC gate,
//! supporting both Light & Dark OKLCH themes and bilingual VI/EN localization.

use taskgov_policy::DecisionOutcome;
use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_budget_ruler, draw_line_chart, push_text};
use super::i18n::{outcome_label, plain_action, strings, Locale};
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
        let gap = 14;
        let col_w = (w - gap) / 2;
        let row_h = ((h - gap * 2) / 3).max(140);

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

        let cpu_sub = match self.prefs.locale {
            Locale::Vi => format!("{} tiến trình, {} luồng", s.process_count, s.thread_count),
            Locale::En => format!("{} processes, {} threads", s.process_count, s.thread_count),
        };
        let ram_sub = match self.prefs.locale {
            Locale::Vi => format!("Đang dùng {ram_used:.1} GB / {ram_tot:.1} GB"),
            Locale::En => format!("{ram_used:.1} GB used of {ram_tot:.1} GB"),
        };

        draw_line_chart(
            ops,
            &pal,
            x,
            y,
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
            y,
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

        let y1 = y + row_h + gap;
        let gpu_sub = match s.gpu_percent {
            Some(_) => {
                let m = s
                    .gpu_dedicated_used_bytes
                    .unwrap_or(0)
                    .max(s.gpu_shared_used_bytes.unwrap_or(0)) as f64
                    / (1024.0 * 1024.0);
                match self.prefs.locale {
                    Locale::Vi => format!("{m:.0} MiB bộ nhớ đồ họa"),
                    Locale::En => format!("{m:.0} MiB graphics memory"),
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

    pub(super) fn draw_activity_view(&self, ops: &mut Vec<DrawOp>, x: i32, y: i32, w: i32, h: i32) {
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

        let row_h = 46;
        let max_rows = (h / row_h).max(1) as usize;
        for (i, d) in decisions.iter().take(max_rows).enumerate() {
            let ry = y + (i as i32) * row_h;
            let tag = outcome_label(&d.outcome, self.prefs.locale);
            let col = match d.outcome {
                DecisionOutcome::Applied | DecisionOutcome::Failed(_) => pal.signal_red,
                DecisionOutcome::DryRunLogged => pal.ink_secondary,
                _ => pal.ink_muted,
            };
            push_text(
                ops,
                x,
                ry + 4,
                w - 116,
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
                x,
                ry + 24,
                w - 116,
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
                x + w - 104,
                ry + 6,
                104,
                18,
                tag,
                col,
                false,
                false,
                FontTier::Small,
                true,
            );
            ops.push(DrawOp::Line {
                x1: x,
                y1: ry + row_h - 1,
                x2: x + w,
                y2: ry + row_h - 1,
                color: pal.border_hair,
            });
        }
    }

    pub(super) fn draw_diagnostics_view(
        &self,
        ops: &mut Vec<DrawOp>,
        x: i32,
        y: i32,
        w: i32,
        _h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let s = self.snapshot.sample;
        let (q_hat, budget, cusum) = s
            .conformal_latency
            .map(|c| (c.conformal_upper_ms, c.budget_ms, c.e_cusum_value))
            .unwrap_or((0.0, 2.0, 0.0));
        let displayed_q = self.motion.ruler_q_hat.value().max(0.0);

        ops.push(DrawOp::RoundRect {
            x,
            y,
            w,
            h: 112,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_hair),
        });
        push_text(
            ops,
            x + 20,
            y + 16,
            280,
            22,
            t.diag_gate_title,
            pal.ink_primary,
            true,
            false,
            FontTier::Body,
            false,
        );
        let q_label = match self.prefs.locale {
            Locale::Vi => format!("q_hat {q_hat:.2} ms / ngưỡng {budget:.1} ms"),
            Locale::En => format!("q_hat {q_hat:.2} ms / budget {budget:.1} ms"),
        };
        push_text(
            ops,
            x + w - 300,
            y + 16,
            280,
            22,
            &q_label,
            if q_hat > budget {
                pal.signal_red
            } else {
                pal.ink_primary
            },
            false,
            true,
            FontTier::Body,
            true,
        );
        draw_budget_ruler(ops, &pal, x + 20, y + 52, w - 40, displayed_q, budget);

        let foot_txt = match self.prefs.locale {
            Locale::Vi => format!(
                "e-CUSUM {cusum:.2}     Tiến trình chặn uPIP {}     Chu trình khóa chết {}",
                self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
                self.snapshot.wct_dependency.deadlock_cycle_pids.len()
            ),
            Locale::En => format!(
                "e-CUSUM {cusum:.2}     uPIP blockers {}     Deadlock cycles {}",
                self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
                self.snapshot.wct_dependency.deadlock_cycle_pids.len()
            ),
        };
        push_text(
            ops,
            x + 20,
            y + 82,
            w - 40,
            18,
            &foot_txt,
            pal.ink_muted,
            false,
            true,
            FontTier::Small,
            false,
        );

        let svc_mib = s.self_kpi.rss_bytes as f64 / (1024.0 * 1024.0);
        let gui_mib = self.ui_rss_bytes as f64 / (1024.0 * 1024.0);
        let rows = [
            (
                t.diag_conn,
                if self.is_service_client() {
                    t.diag_conn_ipc.to_string()
                } else {
                    t.diag_conn_standalone.to_string()
                },
            ),
            (
                t.diag_svc_overhead,
                format!("{:.2}% CPU   {svc_mib:.1} MiB RSS", s.self_kpi.cpu_percent),
            ),
            (
                t.diag_gui_footprint,
                match self.prefs.locale {
                    Locale::Vi => format!(
                        "{gui_mib:.1} MiB RSS   {} handle   {} đối tượng GDI",
                        self.ui_handles, self.ui_gdi_objects
                    ),
                    Locale::En => format!(
                        "{gui_mib:.1} MiB RSS   {} handles   {} GDI objects",
                        self.ui_handles, self.ui_gdi_objects
                    ),
                },
            ),
            (
                t.diag_restrained,
                match self.prefs.locale {
                    Locale::Vi => format!(
                        "{} đang áp dụng   {} đang theo dõi",
                        self.enforced_restraints, self.active_restraints
                    ),
                    Locale::En => format!(
                        "{} enforced   {} tracked",
                        self.enforced_restraints, self.active_restraints
                    ),
                },
            ),
            (
                t.diag_cores,
                match self.prefs.locale {
                    Locale::Vi => format!("{} luồng xử lý logic", self.topology_logical_count()),
                    Locale::En => format!("{} logical cores", self.topology_logical_count()),
                },
            ),
        ];

        let mut ry = y + 136;
        for (k, v) in rows {
            push_text(
                ops,
                x,
                ry,
                220,
                22,
                k,
                pal.ink_muted,
                false,
                false,
                FontTier::Body,
                false,
            );
            push_text(
                ops,
                x + 230,
                ry,
                w - 230,
                22,
                &v,
                pal.ink_primary,
                false,
                true,
                FontTier::Body,
                false,
            );
            ops.push(DrawOp::Line {
                x1: x,
                y1: ry + 32,
                x2: x + w,
                y2: ry + 32,
                color: pal.border_hair,
            });
            ry += 40;
        }
    }
}
