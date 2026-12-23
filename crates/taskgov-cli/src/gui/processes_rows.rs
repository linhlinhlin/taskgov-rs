//! Process table row rendering (app groups, native `.exe` icons, CPU micro-bars, status pills)
//! for `wtm gui` (`#![forbid(unsafe_code)]`).

use taskgov_core::ProcessIdentity;
use taskgov_sys::{DrawOp, FontTier};

use super::charts::{push_text, push_text_centered};
use super::draw::draw_button;
use super::grouping::{group_key_id, DisplayRow};
use super::i18n::strings;
use super::icons::{draw_chevron_down, draw_chevron_right};
use super::theme::{HitRect, HitTarget, ProcCategoryFilter, ProcViewMode};
use super::GuiApp;
use crate::format::{fmt_mib, fmt_rate, truncate_str};

pub(super) struct ProcTableLayout {
    pub(super) x: i32,
    pub(super) w: i32,
    pub(super) tbl_y: i32,
    pub(super) tbl_h: i32,
    pub(super) compact: bool,
    pub(super) col_name_x: i32,
    pub(super) col_pid_x: i32,
    pub(super) col_pid_w: i32,
    pub(super) col_cpu_x: i32,
    pub(super) col_cpu_w: i32,
    pub(super) col_mem_x: i32,
    pub(super) col_mem_w: i32,
    pub(super) col_disk_x: i32,
    pub(super) col_disk_w: i32,
    pub(super) col_status_x: i32,
    pub(super) col_status_w: i32,
    pub(super) col_chev_x: i32,
    pub(super) col_chev_w: i32,
}

impl GuiApp {
    pub(super) fn draw_process_table_rows(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        rows: &[DisplayRow],
        has_query: bool,
        inspected: Option<ProcessIdentity>,
        lay: &ProcTableLayout,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);

        let cap =
            if self.show_all_rows || has_query || self.proc_category != ProcCategoryFilter::All {
                rows.len()
            } else {
                28.min(rows.len())
            };
        let show_more_h = if !self.show_all_rows && rows.len() > cap {
            32
        } else {
            0
        };
        let row_h = 30;
        let max_vis = ((lay.tbl_h - 32 - show_more_h) / row_h).max(1) as usize;
        let start = self.proc_scroll.min(cap.saturating_sub(1));

        if rows.is_empty() {
            push_text(
                ops,
                lay.col_name_x,
                lay.tbl_y + 44,
                lay.w - 24,
                22,
                t.search_no_match,
                pal.ink_muted,
                false,
                false,
                FontTier::Body,
                false,
            );
        }

        for (i, row) in rows.iter().take(cap).skip(start).take(max_vis).enumerate() {
            let ry = lay.tbl_y + 32 + (i as i32) * row_h;
            let selected = !row.is_group && inspected == Some(row.identity);
            let target = if row.is_group {
                HitTarget::ToggleAppGroup(group_key_id(&row.group_key))
            } else {
                HitTarget::SelectProcessRow(row.identity)
            };
            let row_hovered = self.hovered_target == Some(target) && !selected;

            if selected {
                ops.push(DrawOp::RoundRect {
                    x: lay.x,
                    y: ry,
                    w: lay.w,
                    h: row_h - 2,
                    radius: 6,
                    fill: Some(pal.bg_elevated),
                    stroke: None,
                });
            } else if row_hovered {
                ops.push(DrawOp::RoundRect {
                    x: lay.x,
                    y: ry,
                    w: lay.w,
                    h: row_h - 2,
                    radius: 6,
                    fill: Some(pal.bg_hover),
                    stroke: None,
                });
            }
            hits.push(HitRect {
                x: lay.x,
                y: ry,
                w: lay.w,
                h: row_h - 2,
                target,
            });

            let indent_step = if lay.compact { 12 } else { 16 };
            let indent_px = (row.indent as i32) * indent_step;
            if row.indent > 0 {
                let gx = lay.col_name_x + indent_px - 8;
                ops.push(DrawOp::Line {
                    x1: gx,
                    y1: ry + 4,
                    x2: gx,
                    y2: ry + row_h - 6,
                    color: pal.border_hair,
                });
            }

            let mut cur_x = lay.col_name_x + indent_px;
            if row.is_group {
                if row.expanded {
                    draw_chevron_down(ops, cur_x + 5, ry + row_h / 2 - 1, pal.ink_secondary);
                } else {
                    draw_chevron_right(ops, cur_x + 5, ry + row_h / 2 - 1, pal.ink_secondary);
                }
                cur_x += 15;
            } else if self.proc_view_mode == ProcViewMode::Grouped && row.indent == 0 {
                cur_x += 15;
            }

            ops.push(DrawOp::AppIcon {
                x: cur_x,
                y: ry + 6,
                size: 16,
                path: row.image_path.clone(),
                fallback_color: if row.is_foreground {
                    pal.accent_focus
                } else {
                    pal.ink_muted
                },
            });
            cur_x += 22;

            let label_w = (lay.col_pid_x - 8 - cur_x).max(0);
            let display_title = if row.is_group {
                format!("{} ({})", truncate_str(&row.friendly_name, 26), row.count)
            } else if row.friendly_name.eq_ignore_ascii_case(&row.exe_name) || row.indent > 0 {
                truncate_str(&row.exe_name, 30)
            } else {
                truncate_str(&row.friendly_name, 30)
            };
            push_text(
                ops,
                cur_x,
                ry + 4,
                label_w,
                20,
                &display_title,
                if row.indent > 0 {
                    pal.ink_secondary
                } else {
                    pal.ink_primary
                },
                row.is_group,
                false,
                FontTier::Body,
                false,
            );

            let pid_str = if row.is_group {
                format!("{}×", row.count)
            } else {
                row.pid.to_string()
            };
            push_text(
                ops,
                lay.col_pid_x,
                ry + 4,
                lay.col_pid_w,
                20,
                &pid_str,
                pal.ink_muted,
                false,
                true,
                FontTier::Body,
                true,
            );
            push_text(
                ops,
                lay.col_cpu_x,
                ry + 3,
                lay.col_cpu_w,
                19,
                &format!("{:.1}%", row.cpu_percent),
                if row.is_high_load {
                    pal.signal_red
                } else {
                    pal.ink_primary
                },
                false,
                true,
                FontTier::Body,
                true,
            );
            if row.cpu_percent >= 0.4 {
                let frac = (row.cpu_percent as f64 / 100.0).clamp(0.06, 1.0);
                let bw = (frac * (lay.col_cpu_w - 8) as f64).round() as i32;
                ops.push(DrawOp::RoundRect {
                    x: lay.col_cpu_x + lay.col_cpu_w - bw,
                    y: ry + 23,
                    w: bw.max(4),
                    h: 2,
                    radius: 1,
                    fill: Some(if row.is_high_load {
                        pal.signal_red
                    } else {
                        pal.border_strong
                    }),
                    stroke: None,
                });
            }
            push_text(
                ops,
                lay.col_mem_x,
                ry + 4,
                lay.col_mem_w,
                20,
                &fmt_mib(row.working_set_bytes),
                pal.ink_secondary,
                false,
                true,
                FontTier::Body,
                true,
            );
            push_text(
                ops,
                lay.col_disk_x,
                ry + 4,
                lay.col_disk_w,
                20,
                &fmt_rate(row.io_bps),
                pal.ink_muted,
                false,
                true,
                FontTier::Body,
                true,
            );

            if row.is_restrained {
                ops.push(DrawOp::RoundRect {
                    x: lay.col_status_x + 4,
                    y: ry + 4,
                    w: lay.col_status_w - 4,
                    h: 20,
                    radius: 5,
                    fill: Some(pal.signal_red_bg),
                    stroke: None,
                });
                push_text_centered(
                    ops,
                    lay.col_status_x + 4,
                    ry + 4,
                    lay.col_status_w - 4,
                    20,
                    t.badge_restrained,
                    pal.signal_red,
                    true,
                    FontTier::Small,
                );
            } else if row.is_high_load {
                ops.push(DrawOp::RoundRect {
                    x: lay.col_status_x + 12,
                    y: ry + 4,
                    w: lay.col_status_w - 12,
                    h: 20,
                    radius: 5,
                    fill: Some(pal.signal_red_bg),
                    stroke: None,
                });
                push_text_centered(
                    ops,
                    lay.col_status_x + 12,
                    ry + 4,
                    lay.col_status_w - 12,
                    20,
                    t.badge_high_load,
                    pal.signal_red,
                    false,
                    FontTier::Small,
                );
            } else if row.is_foreground {
                push_text(
                    ops,
                    lay.col_status_x,
                    ry + 5,
                    lay.col_status_w,
                    18,
                    t.badge_active,
                    pal.ink_secondary,
                    false,
                    false,
                    FontTier::Small,
                    true,
                );
            }

            if !row.is_group {
                draw_chevron_right(
                    ops,
                    lay.col_chev_x + lay.col_chev_w / 2,
                    ry + row_h / 2 - 1,
                    if selected || row_hovered {
                        pal.ink_primary
                    } else {
                        pal.ink_muted
                    },
                );
            }
        }

        if show_more_h > 0 {
            let more_y = lay.tbl_y + lay.tbl_h - 30;
            draw_button(
                ops,
                hits,
                lay.x,
                more_y,
                172,
                28,
                &format!("{} ({})", t.show_all_prefix, rows.len()),
                pal.bg_surface,
                pal.border_subtle,
                pal.ink_secondary,
                HitTarget::ToggleShowMore,
            );
        }
    }
}
