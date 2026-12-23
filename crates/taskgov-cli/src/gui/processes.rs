//! Primary `Processes` view with Task Manager-grade App Grouping (`Gom cụm` / `Phẳng` / `Cây`),
//! category pills, real native Windows `.exe` icons, live search, spring gauges, and interactive
//! Process Inspector drawer for `wtm gui` (`#![forbid(unsafe_code)]`).

use taskgov_sys::{DrawOp, FontTier};

use super::charts::{push_text, push_text_centered};
use super::draw::{draw_button, draw_ghost_button};
use super::grouping::{build_display_rows, group_key_id, DisplayRow};
use super::i18n::{strings, Locale};
use super::icons::{draw_chevron_down, draw_chevron_right, draw_search_icon, draw_sort_arrow};
use super::theme::{GuiSort, HitRect, HitTarget, ProcCategoryFilter, ProcViewMode};
use super::GuiApp;
use crate::format::{fmt_mib, fmt_rate, truncate_str};

impl GuiApp {
    pub(super) fn display_rows(&self) -> Vec<DisplayRow> {
        build_display_rows(
            &self.snapshot.processes,
            &self.meta_cache,
            self.proc_view_mode,
            self.proc_category,
            self.sort_by,
            &self.search_query,
            &self.expanded_groups,
            &self.manual_restrained_pids,
        )
    }

    pub(super) fn draw_processes_view(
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
        let s = self.snapshot.sample;
        let ram_used = s.used_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let ram_tot = s.total_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let gpu_txt = s
            .gpu_percent
            .map(|p| format!("{p:.1}%"))
            .unwrap_or_else(|| t.unavailable.into());
        let (resp_txt, resp_alert) = s
            .conformal_latency
            .map(|c| {
                (
                    format!("{:.1} ms", c.conformal_upper_ms),
                    c.conformal_upper_ms > c.budget_ms,
                )
            })
            .unwrap_or_else(|| ("—".into(), false));

        // 1. Borderless 4-metric live summary strip with closed-form spring hairline gauges.
        let metrics = [
            (
                t.metric_cpu,
                format!("{:.1}%", s.total_cpu_percent),
                s.total_cpu_percent >= 80.0,
                self.motion.cpu_bar.value(),
                (w * 18) / 100,
            ),
            (
                t.metric_memory,
                format!("{ram_used:.1} / {ram_tot:.1} GB"),
                s.memory_load_percent >= 85,
                self.motion.mem_bar.value(),
                (w * 34) / 100,
            ),
            (
                t.metric_gpu,
                gpu_txt,
                s.gpu_percent.unwrap_or(0.0) >= 80.0,
                self.motion.gpu_bar.value(),
                (w * 24) / 100,
            ),
            (
                t.metric_response,
                resp_txt,
                resp_alert,
                self.motion.resp_bar.value(),
                w - (w * 76) / 100,
            ),
        ];
        let mut mx = x;
        for (lbl, val, alert, frac, cw) in &metrics {
            let cell_w = cw - 16;
            push_text(
                ops,
                mx,
                y,
                cell_w,
                16,
                lbl,
                pal.ink_muted,
                false,
                false,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                mx,
                y + 18,
                cell_w,
                28,
                val,
                if *alert {
                    pal.signal_red
                } else {
                    pal.ink_primary
                },
                true,
                true,
                FontTier::Title,
                false,
            );
            let bar_w = cell_w.clamp(40, 180);
            ops.push(DrawOp::RoundRect {
                x: mx,
                y: y + 48,
                w: bar_w,
                h: 3,
                radius: 1,
                fill: Some(pal.border_hair),
                stroke: None,
            });
            let fw = (frac.clamp(0.0, 1.0) * bar_w as f64).round() as i32;
            if fw > 0 {
                ops.push(DrawOp::RoundRect {
                    x: mx,
                    y: y + 48,
                    w: fw.max(3).min(bar_w),
                    h: 3,
                    radius: 1,
                    fill: Some(if *alert {
                        pal.signal_red
                    } else {
                        pal.ink_secondary
                    }),
                    stroke: None,
                });
            }
            mx += *cw;
        }

        // 2. Clean borderless toolbar: live search + segmented mode rail (Grouped | Flat | Tree).
        let rows = self.display_rows();
        let bar_y = y + 62;
        let seg_w = 236;
        let seg_x = x + w - seg_w;
        let search_w = (seg_x - x - 14).clamp(180, 320);

        ops.push(DrawOp::RoundRect {
            x,
            y: bar_y,
            w: search_w,
            h: 30,
            radius: 8,
            fill: Some(pal.bg_surface),
            stroke: Some(if self.search_focused {
                pal.accent_focus
            } else {
                pal.border_subtle
            }),
        });
        draw_search_icon(
            ops,
            x + 10,
            bar_y + 9,
            if self.search_focused {
                pal.accent_focus
            } else {
                pal.ink_muted
            },
        );
        let has_query = !self.search_query.is_empty();
        let query_disp = if has_query {
            if self.search_focused {
                format!("{}|", self.search_query)
            } else {
                self.search_query.clone()
            }
        } else if self.search_focused {
            "|".into()
        } else {
            t.search_placeholder.into()
        };
        push_text(
            ops,
            x + 28,
            bar_y + 5,
            search_w - if has_query { 58 } else { 36 },
            20,
            &query_disp,
            if has_query || self.search_focused {
                pal.ink_primary
            } else {
                pal.ink_muted
            },
            false,
            false,
            FontTier::Small,
            false,
        );
        hits.push(HitRect {
            x,
            y: bar_y,
            w: search_w - if has_query { 28 } else { 0 },
            h: 30,
            target: HitTarget::FocusSearch,
        });
        if has_query {
            let clr_x = x + search_w - 26;
            push_text_centered(
                ops,
                clr_x,
                bar_y + 4,
                22,
                22,
                "×",
                pal.ink_muted,
                true,
                FontTier::Body,
            );
            hits.push(HitRect {
                x: clr_x,
                y: bar_y,
                w: 26,
                h: 30,
                target: HitTarget::ClearSearch,
            });
        }

        // Borderless tonal segmented control for Grouped | Flat | Tree.
        ops.push(DrawOp::RoundRect {
            x: seg_x,
            y: bar_y,
            w: seg_w,
            h: 30,
            radius: 8,
            fill: Some(pal.bg_surface),
            stroke: None,
        });
        let seg_item_w = (seg_w - 6) / 3;
        for (idx, (mode, lbl)) in [
            (ProcViewMode::Grouped, t.mode_grouped),
            (ProcViewMode::Flat, t.mode_flat),
            (ProcViewMode::Tree, t.mode_tree),
        ]
        .iter()
        .enumerate()
        {
            let sx = seg_x + 3 + (idx as i32) * seg_item_w;
            let active = self.proc_view_mode == *mode;
            let hov = self.hovered_target == Some(HitTarget::SetProcViewMode(*mode)) && !active;
            draw_ghost_button(
                ops,
                hits,
                sx,
                bar_y + 3,
                seg_item_w,
                24,
                lbl,
                if active {
                    Some(pal.bg_elevated)
                } else if hov {
                    Some(pal.bg_hover)
                } else {
                    None
                },
                if active || hov {
                    pal.ink_primary
                } else {
                    pal.ink_muted
                },
                HitTarget::SetProcViewMode(*mode),
            );
        }

        // 3. Borderless category filter pills + live count reconciliation.
        let pill_y = bar_y + 36;
        let mut px = x;
        for (cat, lbl, pw) in [
            (ProcCategoryFilter::All, t.cat_all, 64),
            (ProcCategoryFilter::Apps, t.cat_apps, 78),
            (ProcCategoryFilter::Background, t.cat_bg, 108),
            (ProcCategoryFilter::HighLoad, t.cat_high, 74),
        ] {
            let active = self.proc_category == cat;
            let hov = self.hovered_target == Some(HitTarget::SetProcCategory(cat)) && !active;
            draw_ghost_button(
                ops,
                hits,
                px,
                pill_y,
                pw,
                24,
                lbl,
                if active {
                    Some(pal.bg_elevated)
                } else if hov {
                    Some(pal.bg_hover)
                } else {
                    None
                },
                if active || hov {
                    pal.ink_primary
                } else {
                    pal.ink_muted
                },
                HitTarget::SetProcCategory(cat),
            );
            px += pw + 4;
        }

        let count_lbl = match self.prefs.locale {
            Locale::Vi => {
                if self.proc_view_mode == ProcViewMode::Grouped {
                    format!(
                        "{} nhóm / {} tiến trình{}",
                        rows.len(),
                        self.snapshot.processes.len(),
                        if self.enforced_restraints > 0 {
                            format!("  •  {} kìm hãm", self.enforced_restraints)
                        } else {
                            String::new()
                        }
                    )
                } else {
                    format!(
                        "{} / {} tiến trình",
                        rows.len(),
                        self.snapshot.processes.len()
                    )
                }
            }
            Locale::En => {
                if self.proc_view_mode == ProcViewMode::Grouped {
                    format!(
                        "{} groups / {} processes{}",
                        rows.len(),
                        self.snapshot.processes.len(),
                        if self.enforced_restraints > 0 {
                            format!("  •  {} restrained", self.enforced_restraints)
                        } else {
                            String::new()
                        }
                    )
                } else {
                    format!(
                        "{} / {} processes",
                        rows.len(),
                        self.snapshot.processes.len()
                    )
                }
            }
        };
        push_text(
            ops,
            px + 8,
            pill_y + 3,
            (x + w - px - 8).max(80),
            18,
            &count_lbl,
            pal.ink_muted,
            false,
            true,
            FontTier::Small,
            true,
        );

        let inspected_proc = self
            .overlay
            .inspected_identity()
            .and_then(|id| self.snapshot.processes.iter().find(|p| p.identity == id));
        let inspected = inspected_proc.map(|p| p.identity);
        let tbl_y = pill_y + 30;
        let drawer_h = if inspected_proc.is_some() { 188 } else { 0 };
        let tbl_h = (h - (tbl_y - y) - drawer_h - if drawer_h > 0 { 10 } else { 0 }).max(140);

        let compact = w < 680;
        let gap = if compact { 8 } else { 10 };
        let col_chev_w = 18;
        let col_status_w = if compact { 90 } else { 100 };
        let col_disk_w = if compact { 78 } else { 90 };
        let col_mem_w = if compact { 78 } else { 88 };
        let col_cpu_w = if compact { 64 } else { 72 };
        let col_pid_w = if compact { 56 } else { 64 };
        let col_chev_x = x + w - col_chev_w;
        let col_status_x = col_chev_x - if compact { 6 } else { 8 } - col_status_w;
        let col_disk_x = col_status_x - gap - col_disk_w;
        let col_mem_x = col_disk_x - gap - col_mem_w;
        let col_cpu_x = col_mem_x - gap - col_cpu_w;
        let col_pid_x = col_cpu_x - gap - col_pid_w;
        let col_name_x = x + 10;
        let col_name_w = (col_pid_x - 10 - col_name_x).max(0);

        let hdrs: [(i32, i32, &str, Option<GuiSort>, bool); 6] = [
            (
                col_name_x,
                col_name_w,
                t.col_process,
                Some(GuiSort::Name),
                false,
            ),
            (col_pid_x, col_pid_w, t.col_pid, Some(GuiSort::Pid), true),
            (col_cpu_x, col_cpu_w, t.col_cpu, Some(GuiSort::Cpu), true),
            (
                col_mem_x,
                col_mem_w,
                t.col_memory,
                Some(GuiSort::Memory),
                true,
            ),
            (
                col_disk_x,
                col_disk_w,
                t.col_disk,
                Some(GuiSort::DiskIo),
                true,
            ),
            (col_status_x, col_status_w, t.col_status, None, true),
        ];
        for (hx, hw, label, sort_opt, right) in hdrs {
            let is_sorted = sort_opt == Some(self.sort_by);
            let txt_w = if is_sorted && right { hw - 12 } else { hw };
            push_text(
                ops,
                hx,
                tbl_y + 3,
                txt_w,
                20,
                label,
                if is_sorted {
                    pal.ink_primary
                } else {
                    pal.ink_muted
                },
                false,
                false,
                FontTier::Small,
                right,
            );
            if is_sorted {
                let ax = if right { hx + hw - 5 } else { hx + 68 };
                draw_sort_arrow(ops, ax, tbl_y + 12, pal.ink_primary);
            }
            if let Some(sort) = sort_opt {
                hits.push(HitRect {
                    x: hx,
                    y: tbl_y,
                    w: hw,
                    h: 26,
                    target: HitTarget::SortBy(sort),
                });
            }
        }
        ops.push(DrawOp::Line {
            x1: x,
            y1: tbl_y + 27,
            x2: x + w,
            y2: tbl_y + 27,
            color: pal.border_subtle,
        });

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
        let max_vis = ((tbl_h - 32 - show_more_h) / row_h).max(1) as usize;
        let start = self.proc_scroll.min(cap.saturating_sub(1));

        if rows.is_empty() {
            push_text(
                ops,
                col_name_x,
                tbl_y + 44,
                w - 24,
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
            let ry = tbl_y + 32 + (i as i32) * row_h;
            let selected = !row.is_group && inspected == Some(row.identity);
            let target = if row.is_group {
                HitTarget::ToggleAppGroup(group_key_id(&row.group_key))
            } else {
                HitTarget::SelectProcessRow(row.identity)
            };
            let row_hovered = self.hovered_target == Some(target) && !selected;

            if selected {
                ops.push(DrawOp::RoundRect {
                    x,
                    y: ry,
                    w,
                    h: row_h - 2,
                    radius: 6,
                    fill: Some(pal.bg_elevated),
                    stroke: None,
                });
            } else if row_hovered {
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
            hits.push(HitRect {
                x,
                y: ry,
                w,
                h: row_h - 2,
                target,
            });

            let indent_step = if compact { 12 } else { 16 };
            let indent_px = (row.indent as i32) * indent_step;
            if row.indent > 0 {
                let gx = col_name_x + indent_px - 8;
                ops.push(DrawOp::Line {
                    x1: gx,
                    y1: ry + 4,
                    x2: gx,
                    y2: ry + row_h - 6,
                    color: pal.border_hair,
                });
            }

            let mut cur_x = col_name_x + indent_px;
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

            // Real native Windows .exe icon (16×16, cached, zero GDI leaks!).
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

            let label_w = (col_pid_x - 8 - cur_x).max(0);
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
                col_pid_x,
                ry + 4,
                col_pid_w,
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
                col_cpu_x,
                ry + 3,
                col_cpu_w,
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
                let bw = (frac * (col_cpu_w - 8) as f64).round() as i32;
                ops.push(DrawOp::RoundRect {
                    x: col_cpu_x + col_cpu_w - bw,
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
                col_mem_x,
                ry + 4,
                col_mem_w,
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
                col_disk_x,
                ry + 4,
                col_disk_w,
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
                    x: col_status_x + 4,
                    y: ry + 4,
                    w: col_status_w - 4,
                    h: 20,
                    radius: 5,
                    fill: Some(pal.signal_red_bg),
                    stroke: None,
                });
                push_text_centered(
                    ops,
                    col_status_x + 4,
                    ry + 4,
                    col_status_w - 4,
                    20,
                    t.badge_restrained,
                    pal.signal_red,
                    true,
                    FontTier::Small,
                );
            } else if row.is_high_load {
                ops.push(DrawOp::RoundRect {
                    x: col_status_x + 12,
                    y: ry + 4,
                    w: col_status_w - 12,
                    h: 20,
                    radius: 5,
                    fill: Some(pal.signal_red_bg),
                    stroke: None,
                });
                push_text_centered(
                    ops,
                    col_status_x + 12,
                    ry + 4,
                    col_status_w - 12,
                    20,
                    t.badge_high_load,
                    pal.signal_red,
                    false,
                    FontTier::Small,
                );
            } else if row.is_foreground {
                push_text(
                    ops,
                    col_status_x,
                    ry + 5,
                    col_status_w,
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
                    col_chev_x + col_chev_w / 2,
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
            let more_y = tbl_y + tbl_h - 30;
            draw_button(
                ops,
                hits,
                x,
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

        if let Some(p) = inspected_proc {
            let dy = tbl_y + tbl_h + 10;
            self.draw_inspector_drawer(ops, hits, p, x, dy, w, drawer_h);
        }
    }
}
