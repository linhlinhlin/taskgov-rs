//! Lower operational workspace panels (`07 LIVE PROCESSES` and `08 DECISION TIMELINE`) for
//! `wtm gui` (`#![forbid(unsafe_code)]`).

use taskgov_core::{LatencyClass, ProcessSnapshot};
use taskgov_policy::{DecisionOutcome, GovernorAction};
use taskgov_sys::{DrawOp, FontTier};

use super::draw::{draw_pill_button, push_text};
use super::theme::{
    GuiSort, HitRect, HitTarget, BG_CARD, BG_INSET, BG_ROW_SELECTED, BORDER_HAIR, DOT_DIM, DOT_ON,
    INK_MUTED, INK_PRIMARY, INK_SECONDARY, SIGNAL_RED,
};
use super::GuiApp;
use crate::format::{fmt_mib, fmt_rate, outcome_tag, truncate_str};

impl GuiApp {
    pub(super) fn draw_process_card(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        ops.push(DrawOp::RoundRect {
            x,
            y,
            w,
            h,
            radius: 14,
            fill: Some(BG_CARD),
            stroke: Some(BORDER_HAIR),
        });

        push_text(
            ops,
            x + 16,
            y + 12,
            260,
            20,
            &format!("07 LIVE PROCESSES ({})", self.snapshot.processes.len()),
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );

        let sorts = [
            GuiSort::Cpu,
            GuiSort::Memory,
            GuiSort::Handles,
            GuiSort::Pid,
        ];
        let mut sx = x + w - 16 - (sorts.len() as i32 * 52) + 6;
        for sort in sorts {
            let active = self.sort_by == sort;
            draw_pill_button(
                ops,
                hits,
                sx,
                y + 10,
                46,
                22,
                sort.label(),
                if active { BG_INSET } else { BG_CARD },
                if active { SIGNAL_RED } else { BORDER_HAIR },
                if active { INK_PRIMARY } else { INK_MUTED },
                HitTarget::SortBy(sort),
            );
            sx += 52;
        }

        // Pixel-locked column geometry shared by header and every data row (zero alignment drift).
        let hdr_y = y + 38;
        let col_pid_x = x + 28;
        let col_pid_w = 54;
        let col_name_x = col_pid_x + col_pid_w + 14;
        let col_lavd_w = 68;
        let col_io_w = 88;
        let col_hnd_w = 58;
        let col_pf_w = 54;
        let col_rss_w = 82;
        let col_cpu_w = 56;
        let col_lavd_x = x + w - 16 - col_lavd_w;
        let col_io_x = col_lavd_x - 10 - col_io_w;
        let col_hnd_x = col_io_x - 8 - col_hnd_w;
        let col_pf_x = col_hnd_x - 8 - col_pf_w;
        let col_rss_x = col_pf_x - 8 - col_rss_w;
        let col_cpu_x = col_rss_x - 8 - col_cpu_w;
        let col_name_w = (col_cpu_x - 10 - col_name_x).max(90);

        push_text(
            ops,
            col_pid_x,
            hdr_y,
            col_pid_w,
            18,
            "PID",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            true,
        );
        push_text(
            ops,
            col_name_x,
            hdr_y,
            col_name_w,
            18,
            "PROCESS",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );
        push_text(
            ops,
            col_cpu_x,
            hdr_y,
            col_cpu_w,
            18,
            "CPU%",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            true,
        );
        push_text(
            ops,
            col_rss_x,
            hdr_y,
            col_rss_w,
            18,
            "RSS",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            true,
        );
        push_text(
            ops,
            col_pf_x,
            hdr_y,
            col_pf_w,
            18,
            "PF/s",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            true,
        );
        push_text(
            ops,
            col_hnd_x,
            hdr_y,
            col_hnd_w,
            18,
            "HND",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            true,
        );
        push_text(
            ops,
            col_io_x,
            hdr_y,
            col_io_w,
            18,
            "I/O R+W",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            true,
        );
        push_text(
            ops,
            col_lavd_x,
            hdr_y,
            col_lavd_w,
            18,
            "WINLAVD",
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            true,
        );

        ops.push(DrawOp::Line {
            x1: x + 14,
            y1: hdr_y + 20,
            x2: x + w - 14,
            y2: hdr_y + 20,
            color: BORDER_HAIR,
        });

        let sorted = self.sorted_processes();
        let row_h = 22;
        let max_rows = ((h - 68) / row_h).max(1) as usize;
        let start = self.proc_scroll.min(sorted.len().saturating_sub(1));

        for (vis_idx, p) in sorted.into_iter().skip(start).take(max_rows).enumerate() {
            let abs_idx = start + vis_idx;
            let ry = hdr_y + 25 + (vis_idx as i32) * row_h;
            let selected = abs_idx == self.selected_row;
            if selected {
                ops.push(DrawOp::RoundRect {
                    x: x + 10,
                    y: ry - 1,
                    w: w - 20,
                    h: row_h,
                    radius: 6,
                    fill: Some(BG_ROW_SELECTED),
                    stroke: None,
                });
            }
            hits.push(HitRect {
                x: x + 10,
                y: ry - 1,
                w: w - 20,
                h: row_h,
                target: HitTarget::SelectProcessRow(abs_idx),
            });

            if p.is_foreground {
                ops.push(DrawOp::Circle {
                    cx: x + 18,
                    cy: ry + row_h / 2,
                    r: 3,
                    fill: Some(SIGNAL_RED),
                    stroke: None,
                });
            }

            let is_hot = p.cpu_percent >= 25.0 || p.lavd.class == LatencyClass::BatchHog;
            let row_color = if is_hot {
                SIGNAL_RED
            } else if p.is_foreground || selected {
                INK_PRIMARY
            } else {
                INK_SECONDARY
            };
            let lavd_tag = match p.lavd.class {
                LatencyClass::LatencyCritical => {
                    format!("LC({:.0})", p.lavd.latency_criticality_score)
                }
                LatencyClass::BatchHog => format!("HOG({:.0})", p.lavd.latency_criticality_score),
                LatencyClass::Mixed => format!("MIX({:.0})", p.lavd.latency_criticality_score),
                LatencyClass::Idle => "-".into(),
            };
            let io_total = p
                .io_read_bytes_per_sec
                .saturating_add(p.io_write_bytes_per_sec);
            let num_col = if is_hot { SIGNAL_RED } else { INK_SECONDARY };
            push_text(
                ops,
                col_pid_x,
                ry,
                col_pid_w,
                row_h,
                &p.identity.pid.to_string(),
                INK_MUTED,
                false,
                true,
                FontTier::Body,
                true,
            );
            push_text(
                ops,
                col_name_x,
                ry,
                col_name_w,
                row_h,
                &truncate_str(&p.name, 26),
                row_color,
                p.is_foreground,
                false,
                FontTier::Body,
                false,
            );
            push_text(
                ops,
                col_cpu_x,
                ry,
                col_cpu_w,
                row_h,
                &format!("{:.1}%", p.cpu_percent),
                if is_hot { SIGNAL_RED } else { INK_PRIMARY },
                false,
                true,
                FontTier::Body,
                true,
            );
            push_text(
                ops,
                col_rss_x,
                ry,
                col_rss_w,
                row_h,
                &fmt_mib(p.working_set_bytes),
                num_col,
                false,
                true,
                FontTier::Body,
                true,
            );
            push_text(
                ops,
                col_pf_x,
                ry,
                col_pf_w,
                row_h,
                &format!("{:.0}", p.page_fault_rate_per_sec),
                INK_MUTED,
                false,
                true,
                FontTier::Body,
                true,
            );
            push_text(
                ops,
                col_hnd_x,
                ry,
                col_hnd_w,
                row_h,
                &p.handle_count.to_string(),
                INK_MUTED,
                false,
                true,
                FontTier::Body,
                true,
            );
            push_text(
                ops,
                col_io_x,
                ry,
                col_io_w,
                row_h,
                &fmt_rate(io_total),
                num_col,
                false,
                true,
                FontTier::Body,
                true,
            );
            push_text(
                ops,
                col_lavd_x,
                ry,
                col_lavd_w,
                row_h,
                &lavd_tag,
                if is_hot { SIGNAL_RED } else { INK_MUTED },
                false,
                true,
                FontTier::Small,
                true,
            );
        }
    }

    pub(super) fn draw_audit_card(&self, ops: &mut Vec<DrawOp>, x: i32, y: i32, w: i32, h: i32) {
        ops.push(DrawOp::RoundRect {
            x,
            y,
            w,
            h,
            radius: 14,
            fill: Some(BG_CARD),
            stroke: Some(BORDER_HAIR),
        });

        let decisions = self.decisions();
        push_text(
            ops,
            x + 16,
            y + 12,
            w - 32,
            20,
            &format!("08 DECISION TIMELINE ({})", decisions.len()),
            INK_MUTED,
            false,
            true,
            FontTier::Small,
            false,
        );
        ops.push(DrawOp::Line {
            x1: x + 14,
            y1: y + 36,
            x2: x + w - 14,
            y2: y + 36,
            color: BORDER_HAIR,
        });

        if decisions.is_empty() {
            ops.push(DrawOp::Circle {
                cx: x + 22,
                cy: y + 58,
                r: 3,
                fill: Some(DOT_DIM),
                stroke: None,
            });
            push_text(
                ops,
                x + 34,
                y + 48,
                w - 48,
                20,
                "Nominal — no interventions triggered",
                INK_SECONDARY,
                false,
                false,
                FontTier::Body,
                false,
            );
            push_text(
                ops,
                x + 34,
                y + 70,
                w - 48,
                18,
                "Conformal & WinLAVD thresholds within budget.",
                INK_MUTED,
                false,
                true,
                FontTier::Small,
                false,
            );
            return;
        }

        let item_h = 38;
        let max_items = ((h - 56) / item_h).max(1) as usize;
        let rail_x = x + 22;
        let count = decisions.len().min(max_items);
        if count >= 2 {
            ops.push(DrawOp::Line {
                x1: rail_x,
                y1: y + 54,
                x2: rail_x,
                y2: y + 54 + ((count as i32 - 1) * item_h),
                color: BORDER_HAIR,
            });
        }

        for (i, d) in decisions.iter().take(max_items).enumerate() {
            let iy = y + 44 + (i as i32) * item_h;
            let (dot_fill, dot_stroke, tag_col) = match d.outcome {
                DecisionOutcome::Applied | DecisionOutcome::Failed(_) => {
                    (Some(SIGNAL_RED), None, SIGNAL_RED)
                }
                DecisionOutcome::DryRunLogged => (Some(BG_CARD), Some(DOT_ON), INK_PRIMARY),
                _ => (Some(DOT_DIM), None, INK_MUTED),
            };
            ops.push(DrawOp::Circle {
                cx: rail_x,
                cy: iy + 10,
                r: 4,
                fill: dot_fill,
                stroke: dot_stroke,
            });
            let pid_s = d
                .pid
                .map(|p| format!("#{p}"))
                .unwrap_or_else(|| "SYS".into());
            push_text(
                ops,
                rail_x + 14,
                iy,
                w - 48,
                18,
                &format!(
                    "[{}] {} {}",
                    outcome_tag(&d.outcome),
                    truncate_str(&d.process_name, 16),
                    pid_s
                ),
                tag_col,
                true,
                true,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                rail_x + 14,
                iy + 17,
                w - 48,
                16,
                &truncate_str(&human_action(&d.action), 40),
                INK_MUTED,
                false,
                true,
                FontTier::Small,
                false,
            );
        }
    }

    pub(super) fn sorted_processes(&self) -> Vec<&ProcessSnapshot> {
        let mut sorted: Vec<&ProcessSnapshot> = self.snapshot.processes.iter().collect();
        match self.sort_by {
            GuiSort::Cpu => sorted.sort_by(|a, b| {
                b.cpu_percent
                    .total_cmp(&a.cpu_percent)
                    .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
            }),
            GuiSort::Memory => sorted.sort_by(|a, b| {
                b.working_set_bytes
                    .cmp(&a.working_set_bytes)
                    .then_with(|| b.cpu_percent.total_cmp(&a.cpu_percent))
            }),
            GuiSort::Handles => sorted.sort_by(|a, b| {
                b.handle_count
                    .cmp(&a.handle_count)
                    .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
            }),
            GuiSort::Pid => sorted.sort_by_key(|p| p.identity.pid),
        }
        sorted
    }
}

fn human_action(action: &GovernorAction) -> String {
    match action {
        GovernorAction::RestrainProcess {
            level,
            priority,
            core_tier,
            eco_qos,
            ..
        } => {
            let mut parts = vec![format!("{level:?}"), format!("{priority:?}")];
            if let Some(tier) = core_tier {
                parts.push(format!("{tier:?}"));
            }
            if let Some(eco) = eco_qos {
                parts.push(format!("Eco:{eco:?}"));
            }
            parts.join(" · ")
        }
        GovernorAction::RestoreProcess { priority, .. } => {
            format!("Restore -> {priority:?} & original cores")
        }
        GovernorAction::ApplyStaticRule {
            priority,
            core_tier,
            affinity_mask,
            eco_qos,
        } => {
            let mut parts = Vec::new();
            if let Some(p) = priority {
                parts.push(format!("Prio {p:?}"));
            }
            if let Some(t) = core_tier {
                parts.push(format!("Place {t:?}"));
            }
            if let Some(m) = affinity_mask {
                parts.push(format!("Mask {m:#x}"));
            }
            if let Some(e) = eco_qos {
                parts.push(format!("Eco {e:?}"));
            }
            if parts.is_empty() {
                "Static policy matched".into()
            } else {
                parts.join(" · ")
            }
        }
        GovernorAction::TrimWorkingSet {
            rss_bytes,
            system_memory_load_percent,
        } => format!(
            "SmartTrim {} (RAM {}%)",
            fmt_mib(*rss_bytes),
            system_memory_load_percent
        ),
        GovernorAction::RefaultBackoff {
            page_fault_rate_per_sec,
            next_cooldown_secs,
        } => format!("Refault backoff ({page_fault_rate_per_sec:.0} PF/s · {next_cooldown_secs}s)"),
        GovernorAction::ReportDeadlockCycle {
            foreground_pid,
            involved_pid,
        } => format!("Deadlock cycle FG #{foreground_pid} <-> #{involved_pid}"),
        GovernorAction::SwitchPowerPlan { plan_name, .. } => format!("Power -> {plan_name}"),
        GovernorAction::RestorePowerPlan { .. } => "Restore original Power Plan".into(),
    }
}
