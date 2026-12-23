//! Interactive live Process Inspector drawer for `wtm gui` (`#![forbid(unsafe_code)]`).
//!
//! Renders real native app icon, friendly name, per-PID live CPU% sparkline history, lazily
//! queried real Windows kernel handle breakdowns, Open File Location, Zero-TOCTOU direct OS
//! controls (`Lower priority` / `Restore` / `Trim memory`), and 2-step confirmed `End task`.

use taskgov_core::ProcessSnapshot;
use taskgov_policy::ManualActionKind;
use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_mini_sparkline, push_text};
use super::draw::{draw_button, draw_ghost_button};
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
        let id = p.identity;
        let pid = id.pid;
        let restrained = self.is_manually_restrained(pid);
        let armed_term = self.terminate_confirm == Some(id);
        let resolved_path = self.meta_cache.cached_path(p).unwrap_or("");
        let friendly = self.meta_cache.friendly_name(
            &p.name,
            if resolved_path.is_empty() {
                None
            } else {
                Some(resolved_path)
            },
        );

        // Flat whisper-bordered surface with crisp left accent bar (zero harsh 3D outline).
        ops.push(DrawOp::RoundRect {
            x,
            y: dy,
            w,
            h: drawer_h,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        ops.push(DrawOp::RoundRect {
            x: x + 2,
            y: dy + 14,
            w: 3,
            h: drawer_h - 28,
            radius: 1,
            fill: Some(if armed_term {
                pal.signal_red
            } else {
                pal.accent_focus
            }),
            stroke: None,
        });

        // Action row layout right-to-left:
        // - Armed End Task: Close | Cancel | Confirm end? (hides unrelated buttons -> zero overlap at 920 px!)
        // - Normal:         Close | End task | Folder | Trim | Lower priority / Restore
        let close_w = 52;
        let close_x = x + w - 14 - close_w;
        let left_buttons_edge = if armed_term {
            let cancel_w = 54;
            let tree_w = 96;
            let confirm_w = 114;
            let cancel_x = close_x - 6 - cancel_w;
            let tree_x = cancel_x - 6 - tree_w;
            let confirm_x = tree_x - 6 - confirm_w;
            draw_button(
                ops,
                hits,
                confirm_x,
                dy + 12,
                confirm_w,
                28,
                t.act_confirm_end,
                pal.signal_btn_bg,
                pal.signal_btn_bg,
                pal.signal_red_ink,
                HitTarget::ConfirmTerminate(id),
            );
            draw_button(
                ops,
                hits,
                tree_x,
                dy + 12,
                tree_w,
                28,
                t.act_end_tree,
                pal.signal_red_bg,
                pal.signal_red,
                pal.signal_red,
                HitTarget::ConfirmTerminateTree(id),
            );
            let c_hov = self.hovered_target == Some(HitTarget::CancelTerminate);
            draw_ghost_button(
                ops,
                hits,
                cancel_x,
                dy + 12,
                cancel_w,
                28,
                t.act_cancel,
                Some(if c_hov {
                    pal.bg_elevated
                } else {
                    pal.bg_canvas
                }),
                pal.ink_secondary,
                HitTarget::CancelTerminate,
            );
            confirm_x
        } else {
            let ew = 96;
            let ex = close_x - 6 - ew;
            let e_hov = self.hovered_target == Some(HitTarget::ArmTerminate(id));
            draw_button(
                ops,
                hits,
                ex,
                dy + 12,
                ew,
                28,
                t.act_end_task,
                if e_hov {
                    pal.signal_red_bg
                } else {
                    pal.bg_canvas
                },
                pal.border_subtle,
                if e_hov {
                    pal.signal_red
                } else {
                    pal.ink_secondary
                },
                HitTarget::ArmTerminate(id),
            );
            let folder_w = 84;
            let folder_x = ex - 6 - folder_w;
            let trim_w = 88;
            let trim_x = folder_x - 6 - trim_w;
            let prio_w = 92;
            let prio_x = trim_x - 6 - prio_w;

            let prio_action = if restrained {
                ManualActionKind::Restore
            } else {
                ManualActionKind::Restrain
            };
            let prio_hov = self.hovered_target == Some(HitTarget::ManualAction(id, prio_action));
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
                HitTarget::ManualAction(id, prio_action),
            );
            let trim_hov =
                self.hovered_target == Some(HitTarget::ManualAction(id, ManualActionKind::Trim));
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
                pal.border_subtle,
                pal.ink_primary,
                HitTarget::ManualAction(id, ManualActionKind::Trim),
            );
            let fold_hov = self.hovered_target == Some(HitTarget::OpenFileLocation(id));
            draw_button(
                ops,
                hits,
                folder_x,
                dy + 12,
                folder_w,
                28,
                t.act_open_folder,
                if fold_hov {
                    pal.bg_elevated
                } else {
                    pal.bg_canvas
                },
                pal.border_subtle,
                if resolved_path.is_empty() {
                    pal.ink_muted
                } else {
                    pal.ink_secondary
                },
                HitTarget::OpenFileLocation(id),
            );
            prio_x
        };
        let title_w = (left_buttons_edge - (x + 48) - 10).max(110);

        ops.push(DrawOp::AppIcon {
            x: x + 16,
            y: dy + 14,
            size: 24,
            path: resolved_path.to_string(),
            fallback_color: pal.accent_focus,
        });
        let head_title = if friendly.eq_ignore_ascii_case(&p.name) {
            format!("{}  (PID {})", p.name, pid)
        } else {
            format!("{friendly}  •  {} ({pid})", p.name)
        };
        push_text(
            ops,
            x + 48,
            dy + 11,
            title_w,
            20,
            &truncate_str(&head_title, 44),
            pal.ink_primary,
            true,
            false,
            FontTier::Body,
            false,
        );
        let path_str = if resolved_path.is_empty() {
            t.protected_process
        } else {
            resolved_path
        };
        push_text(
            ops,
            x + 48,
            dy + 33,
            title_w,
            18,
            &truncate_str(path_str, 58),
            pal.ink_muted,
            false,
            true,
            FontTier::Small,
            false,
        );

        let cls_hov = self.hovered_target == Some(HitTarget::CloseInspector);
        draw_ghost_button(
            ops,
            hits,
            close_x,
            dy + 12,
            close_w,
            28,
            t.close,
            if cls_hov { Some(pal.bg_hover) } else { None },
            pal.ink_secondary,
            HitTarget::CloseInspector,
        );

        ops.push(DrawOp::Line {
            x1: x + 16,
            y1: dy + 56,
            x2: x + w - 16,
            y2: dy + 56,
            color: pal.border_subtle,
        });

        let body_y = dy + 64;
        let half_w = (w - 48) / 2;
        let right_x = x + 16 + half_w + 16;

        let detail_line = match self.prefs.locale {
            Locale::Vi => format!(
                "Luồng {} ({} chạy/{} chờ) • GPU {:.1}% ({}) • Riêng {}",
                p.thread_count,
                p.thread_states.running,
                p.thread_states.waiting_sync,
                p.gpu_percent,
                fmt_mib(p.gpu_dedicated_bytes.max(p.gpu_shared_bytes)),
                fmt_mib(p.private_bytes)
            ),
            Locale::En => format!(
                "Threads {} ({} run/{} sync) • GPU {:.1}% ({}) • Priv {}",
                p.thread_count,
                p.thread_states.running,
                p.thread_states.waiting_sync,
                p.gpu_percent,
                fmt_mib(p.gpu_dedicated_bytes.max(p.gpu_shared_bytes)),
                fmt_mib(p.private_bytes)
            ),
        };
        push_text(
            ops,
            x + 16,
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
        // Quick secondary diagnostics links (Wait Chain Explorer + MiniDump) on right header row
        let dump_w = 70;
        let wait_w = 74;
        let dump_x = right_x + half_w - dump_w;
        let wait_x = dump_x - 6 - wait_w;
        draw_button(
            ops,
            hits,
            wait_x,
            body_y - 2,
            wait_w,
            20,
            t.act_wait_chain,
            pal.bg_elevated,
            pal.border_subtle,
            pal.ink_primary,
            HitTarget::OpenWaitChainsFor(id),
        );
        draw_button(
            ops,
            hits,
            dump_x,
            body_y - 2,
            dump_w,
            20,
            t.act_dump,
            pal.bg_canvas,
            pal.border_subtle,
            pal.ink_secondary,
            HitTarget::ManualAction(id, ManualActionKind::CreateDump),
        );
        push_text(
            ops,
            x + 16,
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
            x + 16 + half_w - 64,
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
            x + 16,
            body_y + 42,
            half_w,
            66,
            &hist_slice,
            25.0,
        );

        push_text(
            ops,
            right_x,
            body_y,
            (half_w - 154).max(72),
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
                        fill: Some(pal.bg_canvas),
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
