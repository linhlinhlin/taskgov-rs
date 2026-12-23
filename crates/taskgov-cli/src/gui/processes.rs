//! Primary `Processes` view & inline Process Inspector drawer for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Separated from [`super::draw`] so every Rust source file stays comfortably under the 900 LOC
//! architectural hygiene gate.

use taskgov_core::{LatencyClass, ProcessSnapshot};
use taskgov_sys::{DrawOp, FontTier};

use super::charts::{push_text, push_text_centered};
use super::draw::draw_button;
use super::i18n::{strings, Locale};
use super::icons::{draw_chevron_right, draw_sort_arrow};
use super::theme::{GuiSort, HitRect, HitTarget};
use super::GuiApp;
use crate::format::{fmt_mib, fmt_rate, truncate_str};

impl GuiApp {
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

        let metrics = [
            (
                t.metric_cpu,
                format!("{:.1}%", s.total_cpu_percent),
                s.total_cpu_percent >= 80.0,
                (w * 18) / 100,
            ),
            (
                t.metric_memory,
                format!("{ram_used:.1} / {ram_tot:.1} GB"),
                s.memory_load_percent >= 85,
                (w * 34) / 100,
            ),
            (
                t.metric_gpu,
                gpu_txt,
                s.gpu_percent.unwrap_or(0.0) >= 80.0,
                (w * 24) / 100,
            ),
            (t.metric_response, resp_txt, resp_alert, w - (w * 76) / 100),
        ];
        let mut mx = x;
        for (lbl, val, alert, cw) in &metrics {
            push_text(
                ops,
                mx,
                y,
                cw - 12,
                18,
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
                y + 20,
                cw - 12,
                30,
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
            mx += *cw;
        }

        let inspected_proc = self.overlay.inspected_pid().and_then(|pid| {
            self.snapshot
                .processes
                .iter()
                .find(|p| p.identity.pid == pid)
        });
        let inspected = inspected_proc.map(|p| p.identity.pid);
        let tbl_y = y + 66;
        let drawer_h = if inspected_proc.is_some() { 84 } else { 0 };
        let tbl_h = (h - 66 - drawer_h - if drawer_h > 0 { 12 } else { 0 }).max(180);

        let col_chev_w = 22;
        let col_status_w = 94;
        let col_disk_w = 96;
        let col_mem_w = 92;
        let col_cpu_w = 72;
        let col_pid_w = 68;
        let col_chev_x = x + w - col_chev_w;
        let col_status_x = col_chev_x - 8 - col_status_w;
        let col_disk_x = col_status_x - 12 - col_disk_w;
        let col_mem_x = col_disk_x - 12 - col_mem_w;
        let col_cpu_x = col_mem_x - 12 - col_cpu_w;
        let col_pid_x = col_cpu_x - 12 - col_pid_w;
        let col_name_x = x + 12;
        let col_name_w = (col_pid_x - 14 - col_name_x).max(120);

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
                tbl_y + 4,
                txt_w,
                22,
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
                draw_sort_arrow(ops, ax, tbl_y + 13, pal.ink_primary);
            }
            if let Some(sort) = sort_opt {
                hits.push(HitRect {
                    x: hx,
                    y: tbl_y,
                    w: hw,
                    h: 28,
                    target: HitTarget::SortBy(sort),
                });
            }
        }
        ops.push(DrawOp::Line {
            x1: x,
            y1: tbl_y + 30,
            x2: x + w,
            y2: tbl_y + 30,
            color: pal.border_hair,
        });

        let sorted = self.sorted_processes();
        let cap = if self.show_all_rows {
            sorted.len()
        } else {
            25.min(sorted.len())
        };
        let show_more_h = if !self.show_all_rows && sorted.len() > cap {
            34
        } else {
            0
        };
        let row_h = 30;
        let max_vis = ((tbl_h - 36 - show_more_h) / row_h).max(1) as usize;
        let start = self.proc_scroll.min(cap.saturating_sub(1));

        for (i, p) in sorted
            .iter()
            .take(cap)
            .skip(start)
            .take(max_vis)
            .enumerate()
        {
            let abs_idx = start + i;
            let ry = tbl_y + 36 + (i as i32) * row_h;
            let selected = inspected == Some(p.identity.pid);
            let row_hovered =
                self.hovered_target == Some(HitTarget::SelectProcessRow(abs_idx)) && !selected;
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
                target: HitTarget::SelectProcessRow(abs_idx),
            });

            let is_exc = p.cpu_percent >= 25.0 || p.lavd.class == LatencyClass::BatchHog;
            let io_bps = p
                .io_read_bytes_per_sec
                .saturating_add(p.io_write_bytes_per_sec);

            push_text(
                ops,
                col_name_x,
                ry + 4,
                col_name_w,
                20,
                &truncate_str(&p.name, 34),
                pal.ink_primary,
                false,
                false,
                FontTier::Body,
                false,
            );
            push_text(
                ops,
                col_pid_x,
                ry + 4,
                col_pid_w,
                20,
                &p.identity.pid.to_string(),
                pal.ink_muted,
                false,
                true,
                FontTier::Body,
                true,
            );
            push_text(
                ops,
                col_cpu_x,
                ry + 4,
                col_cpu_w,
                20,
                &format!("{:.1}%", p.cpu_percent),
                if is_exc {
                    pal.signal_red
                } else {
                    pal.ink_primary
                },
                false,
                true,
                FontTier::Body,
                true,
            );
            push_text(
                ops,
                col_mem_x,
                ry + 4,
                col_mem_w,
                20,
                &fmt_mib(p.working_set_bytes),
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
                &fmt_rate(io_bps),
                pal.ink_muted,
                false,
                true,
                FontTier::Body,
                true,
            );

            if is_exc {
                ops.push(DrawOp::RoundRect {
                    x: col_status_x + 10,
                    y: ry + 4,
                    w: col_status_w - 10,
                    h: 20,
                    radius: 5,
                    fill: Some(pal.signal_red_bg),
                    stroke: None,
                });
                push_text_centered(
                    ops,
                    col_status_x + 10,
                    ry + 4,
                    col_status_w - 10,
                    20,
                    t.badge_high_load,
                    pal.signal_red,
                    false,
                    FontTier::Small,
                );
            } else if p.is_foreground {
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

        if show_more_h > 0 {
            let more_y = tbl_y + tbl_h - 32;
            draw_button(
                ops,
                hits,
                x,
                more_y,
                172,
                28,
                &format!("{} ({})", t.show_all_prefix, sorted.len()),
                pal.bg_surface,
                pal.border_hair,
                pal.ink_secondary,
                HitTarget::ToggleShowMore,
            );
        }

        if let Some(p) = inspected_proc {
            let dy = tbl_y + tbl_h + 12;
            ops.push(DrawOp::RoundRect {
                x,
                y: dy,
                w,
                h: drawer_h,
                radius: 10,
                fill: Some(pal.bg_surface),
                stroke: Some(pal.accent_focus),
            });
            push_text(
                ops,
                x + 18,
                dy + 12,
                w - 130,
                22,
                &format!("{}  (PID {})", p.name, p.identity.pid),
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
                dy + 36,
                w - 130,
                18,
                &truncate_str(path_str, 84),
                pal.ink_muted,
                false,
                true,
                FontTier::Small,
                false,
            );
            let detail_line = match self.prefs.locale {
                Locale::Vi => format!(
                    "Luồng {}   Handle {}   Lỗi trang {:.0}/s   Bộ nhớ riêng {}",
                    p.thread_count,
                    p.handle_count,
                    p.page_fault_rate_per_sec,
                    fmt_mib(p.private_bytes)
                ),
                Locale::En => format!(
                    "Threads {}   Handles {}   Page faults {:.0}/s   Private {}",
                    p.thread_count,
                    p.handle_count,
                    p.page_fault_rate_per_sec,
                    fmt_mib(p.private_bytes)
                ),
            };
            push_text(
                ops,
                x + 18,
                dy + 56,
                w - 130,
                18,
                &detail_line,
                pal.ink_secondary,
                false,
                true,
                FontTier::Small,
                false,
            );
            draw_button(
                ops,
                hits,
                x + w - 82,
                dy + 12,
                66,
                28,
                t.close,
                pal.bg_surface,
                pal.border_hair,
                pal.ink_secondary,
                HitTarget::CloseInspector,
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
            GuiSort::DiskIo => sorted.sort_by(|a, b| {
                let da = a
                    .io_read_bytes_per_sec
                    .saturating_add(a.io_write_bytes_per_sec);
                let db = b
                    .io_read_bytes_per_sec
                    .saturating_add(b.io_write_bytes_per_sec);
                db.cmp(&da)
                    .then_with(|| b.cpu_percent.total_cmp(&a.cpu_percent))
            }),
            GuiSort::Pid => sorted.sort_by_key(|p| p.identity.pid),
            GuiSort::Name => sorted.sort_by(|a, b| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            }),
        }
        sorted
    }
}
