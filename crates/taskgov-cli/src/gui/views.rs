//! Secondary desktop views (`Performance`, `Activity`, `Diagnostics`) for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Separated from [`super::draw`] so every Rust source file stays well below the 900 LOC gate.

use taskgov_policy::{DecisionOutcome, GovernorAction};
use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_budget_ruler, draw_line_chart, push_text};
use super::theme::{BG_SURFACE, BORDER_HAIR, INK_MUTED, INK_PRIMARY, INK_SECONDARY, SIGNAL_RED};
use super::GuiApp;
use crate::format::{fmt_mib, fmt_rate};

impl GuiApp {
    pub(super) fn draw_performance_view(
        &self,
        ops: &mut Vec<DrawOp>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        let s = self.snapshot.sample;
        let hist = self.history();
        let gap = 14;
        let col_w = (w - gap) / 2;
        let row_h = ((h - gap * 2) / 3).max(140);

        let cpu_v: Vec<f64> = hist.iter().map(|v| v.total_cpu_percent as f64).collect();
        let ram_v: Vec<f64> = hist.iter().map(|v| v.memory_load_percent as f64).collect();
        let gpu_v: Vec<f64> = hist
            .iter()
            .map(|v| v.gpu_percent.unwrap_or(0.0) as f64)
            .collect();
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

        draw_line_chart(
            ops,
            x,
            y,
            col_w,
            row_h,
            "CPU",
            &format!("{:.1}%", s.total_cpu_percent),
            &format!("{} processes, {} threads", s.process_count, s.thread_count),
            &cpu_v,
            100.0,
            Some(80.0),
        );
        draw_line_chart(
            ops,
            x + col_w + gap,
            y,
            w - col_w - gap,
            row_h,
            "Memory",
            &format!("{}%", s.memory_load_percent),
            &format!("{ram_used:.1} GB used of {ram_tot:.1} GB"),
            &ram_v,
            100.0,
            Some(85.0),
        );

        let y1 = y + row_h + gap;
        let gpu_sub = match s.gpu_percent {
            Some(_) => {
                let m = s
                    .gpu_dedicated_used_bytes
                    .unwrap_or(0)
                    .max(s.gpu_shared_used_bytes.unwrap_or(0)) as f64
                    / (1024.0 * 1024.0);
                format!("{m:.0} MiB graphics memory")
            }
            None => "No active GPU counter".into(),
        };
        draw_line_chart(
            ops,
            x,
            y1,
            col_w,
            row_h,
            "GPU",
            &s.gpu_percent
                .map(|p| format!("{p:.1}%"))
                .unwrap_or_else(|| "—".into()),
            &gpu_sub,
            &gpu_v,
            100.0,
            Some(80.0),
        );
        draw_line_chart(
            ops,
            x + col_w + gap,
            y1,
            w - col_w - gap,
            row_h,
            "Disk",
            &fmt_rate(s.total_io_read_bps.saturating_add(s.total_io_write_bps)),
            &format!(
                "Read {}   Write {}",
                fmt_rate(s.total_io_read_bps),
                fmt_rate(s.total_io_write_bps)
            ),
            &disk_v,
            disk_max,
            None,
        );

        let y2 = y1 + row_h + gap;
        draw_line_chart(
            ops,
            x,
            y2,
            w,
            (h - (y2 - y)).max(120),
            "Network",
            &fmt_rate(s.net_rx_bps.saturating_add(s.net_tx_bps)),
            &format!(
                "Download {}   Upload {}",
                fmt_rate(s.net_rx_bps),
                fmt_rate(s.net_tx_bps)
            ),
            &net_v,
            net_max,
            None,
        );
    }

    pub(super) fn draw_activity_view(&self, ops: &mut Vec<DrawOp>, x: i32, y: i32, w: i32, h: i32) {
        let decisions = self.decisions();
        if decisions.is_empty() {
            push_text(
                ops,
                x,
                y + 40,
                w,
                24,
                "No protection actions recorded yet",
                INK_PRIMARY,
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
                "System load is within your response-time target.",
                INK_MUTED,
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
            let (tag, col) = match d.outcome {
                DecisionOutcome::Applied => ("Applied", SIGNAL_RED),
                DecisionOutcome::DryRunLogged => ("Preview", INK_SECONDARY),
                DecisionOutcome::Failed(_) => ("Failed", SIGNAL_RED),
                _ => ("Skipped", INK_MUTED),
            };
            push_text(
                ops,
                x,
                ry + 4,
                w - 110,
                20,
                &format!("{} — {}", d.process_name, plain_action(&d.action)),
                INK_PRIMARY,
                false,
                false,
                FontTier::Body,
                false,
            );
            let pid_lbl = d
                .pid
                .map(|p| format!("PID {p}"))
                .unwrap_or_else(|| "System".into());
            push_text(
                ops,
                x,
                ry + 24,
                w - 110,
                16,
                &pid_lbl,
                INK_MUTED,
                false,
                true,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                x + w - 96,
                ry + 6,
                96,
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
                color: BORDER_HAIR,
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
        let s = self.snapshot.sample;
        let (q_hat, budget, cusum) = s
            .conformal_latency
            .map(|c| (c.conformal_upper_ms, c.budget_ms, c.e_cusum_value))
            .unwrap_or((0.0, 2.0, 0.0));

        ops.push(DrawOp::RoundRect {
            x,
            y,
            w,
            h: 112,
            radius: 10,
            fill: Some(BG_SURFACE),
            stroke: Some(BORDER_HAIR),
        });
        push_text(
            ops,
            x + 20,
            y + 16,
            280,
            22,
            "Conformal latency gate",
            INK_PRIMARY,
            true,
            false,
            FontTier::Body,
            false,
        );
        push_text(
            ops,
            x + w - 280,
            y + 16,
            260,
            22,
            &format!("q_hat {q_hat:.2} ms / budget {budget:.1} ms"),
            if q_hat > budget {
                SIGNAL_RED
            } else {
                INK_PRIMARY
            },
            false,
            true,
            FontTier::Body,
            true,
        );
        draw_budget_ruler(ops, x + 20, y + 52, w - 40, q_hat, budget);
        push_text(
            ops,
            x + 20,
            y + 82,
            w - 40,
            18,
            &format!(
                "e-CUSUM {cusum:.2}     uPIP blockers {}     Deadlock cycles {}",
                self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
                self.snapshot.wct_dependency.deadlock_cycle_pids.len()
            ),
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );

        let svc_mib = s.self_kpi.rss_bytes as f64 / (1024.0 * 1024.0);
        let gui_mib = self.ui_rss_bytes as f64 / (1024.0 * 1024.0);
        let rows = [
            (
                "Connection",
                if self.is_service_client() {
                    "Named Pipe IPC thin client".to_string()
                } else {
                    "Standalone local collector".to_string()
                },
            ),
            (
                "Service overhead",
                format!("{:.2}% CPU   {svc_mib:.1} MiB RSS", s.self_kpi.cpu_percent),
            ),
            (
                "Desktop UI footprint",
                format!(
                    "{gui_mib:.1} MiB RSS   {} handles   {} GDI objects",
                    self.ui_handles, self.ui_gdi_objects
                ),
            ),
            (
                "Restrained processes",
                format!(
                    "{} enforced   {} tracked",
                    self.enforced_restraints, self.active_restraints
                ),
            ),
            (
                "Processor cores",
                format!("{} logical cores", self.topology_logical_count()),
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
                INK_MUTED,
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
                INK_PRIMARY,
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
                color: BORDER_HAIR,
            });
            ry += 40;
        }
    }
}

fn plain_action(action: &GovernorAction) -> String {
    match action {
        GovernorAction::RestrainProcess {
            priority,
            core_tier,
            ..
        } => match core_tier {
            Some(tier) => format!("Lowered priority to {priority:?} on {tier:?} cores"),
            None => format!("Lowered priority to {priority:?}"),
        },
        GovernorAction::RestoreProcess { .. } => "Restored original priority and cores".into(),
        GovernorAction::ApplyStaticRule {
            core_tier,
            priority,
            ..
        } => match (priority, core_tier) {
            (Some(p), Some(t)) => format!("Applied rule ({p:?}, {t:?} cores)"),
            (None, Some(t)) => format!("Placed on {t:?} cores"),
            (Some(p), None) => format!("Set priority to {p:?}"),
            (None, None) => "Applied custom policy rule".into(),
        },
        GovernorAction::TrimWorkingSet { rss_bytes, .. } => {
            format!("Trimmed idle memory ({})", fmt_mib(*rss_bytes))
        }
        GovernorAction::RefaultBackoff {
            next_cooldown_secs, ..
        } => {
            format!("Paused memory trim for {next_cooldown_secs}s to prevent refaults")
        }
        GovernorAction::ReportDeadlockCycle {
            foreground_pid,
            involved_pid,
        } => {
            format!("Detected wait cycle between PID {foreground_pid} and PID {involved_pid}")
        }
        GovernorAction::SwitchPowerPlan { plan_name, .. } => {
            format!("Switched power plan to {plan_name}")
        }
        GovernorAction::RestorePowerPlan { .. } => "Restored original power plan".into(),
    }
}
