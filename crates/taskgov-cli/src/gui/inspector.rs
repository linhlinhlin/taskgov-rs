//! Interactive live Process Inspector drawer for `wtm gui` (`#![forbid(unsafe_code)]`).
//!
//! Renders per-PID live CPU% sparkline history, lazily queried real Windows kernel handle
//! breakdowns, and Zero-TOCTOU direct OS controls (`Lower priority` / `Restore` / `Trim memory`).

use taskgov_core::ProcessSnapshot;
use taskgov_policy::ManualActionKind;
use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_mini_sparkline, push_text};
use super::draw::draw_button;
use super::i18n::{strings, Locale};
use super::palette::blend_rgb;
use super::theme::{HitRect, HitTarget};
use super::GuiApp;
use crate::format::{fmt_mib, truncate_str};

impl GuiApp {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_inspector_drawer(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        p: &ProcessSnapshot,
        x: i32,
        dy: i32,
        w: i32,
        drawer_h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let pid = p.identity.pid;
        let restrained = self.is_manually_restrained(pid);

        ops.push(DrawOp::RoundRect {
            x,
            y: dy,
            w,
            h: drawer_h,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.accent_focus),
        });

        let close_w = 62;
        let trim_w = 114;
        let prio_w = 116;
        let close_x = x + w - 14 - close_w;
        let trim_x = close_x - 8 - trim_w;
        let prio_x = trim_x - 8 - prio_w;
        let title_w = (prio_x - (x + 18) - 12).max(160);

        push_text(
            ops,
            x + 18,
            dy + 12,
            title_w,
            22,
            &format!("{}  (PID {})", p.name, pid),
            pal.ink_primary,
            true,
            false,
            FontTier::Body,
            false,
        );
        let path_str = p.image_path.as_deref().unwrap_or(t.protected_process);
        push_text(
            ops,
            x + 18,
            dy + 34,
            title_w,
            18,
            &truncate_str(path_str, 76),
            pal.ink_muted,
            false,
            true,
            FontTier::Small,
            false,
        );

        let prio_action = if restrained {
            ManualActionKind::Restore
        } else {
            ManualActionKind::Restrain
        };
        let prio_hov = self.hovered_target == Some(HitTarget::ManualAction(pid, prio_action));
        let prio_fill = if restrained {
            if prio_hov {
                blend_rgb(pal.signal_btn_bg, pal.ink_primary, 0.14)
            } else {
                pal.signal_btn_bg
            }
        } else if prio_hov {
            blend_rgb(pal.primary_bg, pal.ink_secondary, 0.16)
        } else {
            pal.primary_bg
        };
        draw_button(
            ops,
            hits,
            prio_x,
            dy + 12,
            prio_w,
            28,
            if restrained {
                t.act_restore
            } else {
                t.act_restrain
            },
            prio_fill,
            prio_fill,
            if restrained {
                pal.signal_red_ink
            } else {
                pal.primary_ink
            },
            HitTarget::ManualAction(pid, prio_action),
        );
        let trim_hov =
            self.hovered_target == Some(HitTarget::ManualAction(pid, ManualActionKind::Trim));
        draw_button(
            ops,
            hits,
            trim_x,
            dy + 12,
            trim_w,
            28,
            t.act_trim,
            if trim_hov {
                pal.bg_elevated
            } else {
                pal.bg_canvas
            },
            pal.border_strong,
            pal.ink_primary,
            HitTarget::ManualAction(pid, ManualActionKind::Trim),
        );
        draw_button(
            ops,
            hits,
            close_x,
            dy + 12,
            close_w,
            28,
            t.close,
            pal.bg_surface,
            pal.border_hair,
            pal.ink_secondary,
            HitTarget::CloseInspector,
        );

        ops.push(DrawOp::Line {
            x1: x + 18,
            y1: dy + 58,
            x2: x + w - 18,
            y2: dy + 58,
            color: pal.border_hair,
        });

        let body_y = dy + 66;
        let half_w = (w - 52) / 2;
        let right_x = x + 18 + half_w + 16;

        let detail_line = match self.prefs.locale {
            Locale::Vi => format!(
                "Luồng {}  •  Handle {}  •  Ưu tiên {}  •  Riêng {}",
                p.thread_count,
                p.handle_count,
                p.base_priority,
                fmt_mib(p.private_bytes)
            ),
            Locale::En => format!(
                "Threads {}  •  Handles {}  •  Priority {}  •  Private {}",
                p.thread_count,
                p.handle_count,
                p.base_priority,
                fmt_mib(p.private_bytes)
            ),
        };
        push_text(
            ops,
            x + 18,
            body_y,
            half_w,
            18,
            &detail_line,
            pal.ink_secondary,
            false,
            true,
            FontTier::Small,
            false,
        );
        push_text(
            ops,
            x + 18,
            body_y + 22,
            half_w - 64,
            16,
            t.inspector_cpu_trend,
            pal.ink_muted,
            false,
            false,
            FontTier::Small,
            false,
        );
        push_text(
            ops,
            x + 18 + half_w - 64,
            body_y + 22,
            64,
            16,
            &format!("{:.1}%", p.cpu_percent),
            pal.ink_primary,
            true,
            true,
            FontTier::Small,
            true,
        );
        let hist_slice: Vec<f64> = self.inspector_cpu_history.iter().copied().collect();
        draw_mini_sparkline(
            ops,
            &pal,
            x + 18,
            body_y + 42,
            half_w,
            62,
            &hist_slice,
            25.0,
        );

        push_text(
            ops,
            right_x,
            body_y,
            half_w,
            18,
            t.inspector_handles_title,
            pal.ink_muted,
            false,
            false,
            FontTier::Small,
            false,
        );
        match self.inspector_handles {
            Some((hpid, Some(ref summary))) if hpid == pid && !summary.by_type.is_empty() => {
                let top_max = summary.by_type[0].count.max(1) as f64;
                let bar_max_w = (half_w - 150).max(40);
                for (idx, item) in summary.by_type.iter().take(4).enumerate() {
                    let ry = body_y + 24 + (idx as i32) * 21;
                    push_text(
                        ops,
                        right_x,
                        ry,
                        92,
                        18,
                        &truncate_str(&item.type_name, 13),
                        pal.ink_secondary,
                        false,
                        false,
                        FontTier::Small,
                        false,
                    );
                    let bx = right_x + 96;
                    ops.push(DrawOp::RoundRect {
                        x: bx,
                        y: ry + 6,
                        w: bar_max_w,
                        h: 5,
                        radius: 2,
                        fill: Some(pal.border_hair),
                        stroke: None,
                    });
                    let fw = ((item.count as f64 / top_max).clamp(0.05, 1.0) * bar_max_w as f64)
                        .round() as i32;
                    ops.push(DrawOp::RoundRect {
                        x: bx,
                        y: ry + 6,
                        w: fw.max(4).min(bar_max_w),
                        h: 5,
                        radius: 2,
                        fill: Some(pal.accent_focus),
                        stroke: None,
                    });
                    push_text(
                        ops,
                        bx + bar_max_w + 6,
                        ry,
                        48,
                        18,
                        &item.count.to_string(),
                        pal.ink_primary,
                        false,
                        true,
                        FontTier::Small,
                        true,
                    );
                }
            }
            Some((hpid, _)) if hpid == pid => {
                push_text(
                    ops,
                    right_x,
                    body_y + 28,
                    half_w,
                    18,
                    t.inspector_handles_unavailable,
                    pal.ink_muted,
                    false,
                    false,
                    FontTier::Small,
                    false,
                );
            }
            _ => {
                push_text(
                    ops,
                    right_x,
                    body_y + 28,
                    half_w,
                    18,
                    t.inspector_handles_loading,
                    pal.ink_muted,
                    false,
                    false,
                    FontTier::Small,
                    false,
                );
            }
        }
    }
}
