//! Calm desktop application shell & primary `Processes` view for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Secondary views (`Performance`, `Activity`, `Diagnostics`) live in [`super::views`].

use taskgov_core::{LatencyClass, ProcessSnapshot};
use taskgov_sys::{DrawOp, FontTier, Rgb};

use super::charts::{draw_brand_mark, push_text, push_text_centered};
use super::theme::{
    GuiSort, GuiView, HitRect, HitTarget, BG_CANVAS, BG_ELEVATED, BG_SIDEBAR, BG_SURFACE,
    BORDER_HAIR, BORDER_STRONG, INK_MUTED, INK_PRIMARY, INK_SECONDARY, PRIMARY_BG, PRIMARY_INK,
    SIGNAL_RED, SIGNAL_RED_BG, SIGNAL_RED_INK,
};
use super::{GuiApp, GuiBackend};
use crate::format::{fmt_mib, fmt_rate, truncate_str};

impl GuiApp {
    pub(super) fn build_frame(&self, width: i32, height: i32) -> (Vec<DrawOp>, Vec<HitRect>) {
        let mut ops = Vec::with_capacity(512);
        let mut hits = Vec::with_capacity(64);
        let w = width.max(920);
        let h = height.max(620);

        if self.show_welcome {
            self.draw_welcome_view(&mut ops, &mut hits, w, h);
            return (ops, hits);
        }

        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w,
            h,
            color: BG_CANVAS,
        });

        let sidebar_w = 204;
        self.draw_sidebar(&mut ops, &mut hits, sidebar_w, h);

        let main_x = sidebar_w;
        let main_w = w - sidebar_w;
        self.draw_header(&mut ops, &mut hits, main_x, main_w);

        let content_x = main_x + 28;
        let content_y = 74;
        let content_w = main_w - 56;
        let content_h = (h - content_y - 24).max(240);

        match self.active_view {
            GuiView::Processes => self.draw_processes_view(
                &mut ops, &mut hits, content_x, content_y, content_w, content_h,
            ),
            GuiView::Performance => {
                self.draw_performance_view(&mut ops, content_x, content_y, content_w, content_h)
            }
            GuiView::Activity => {
                self.draw_activity_view(&mut ops, content_x, content_y, content_w, content_h)
            }
            GuiView::Diagnostics => {
                self.draw_diagnostics_view(&mut ops, content_x, content_y, content_w, content_h)
            }
        }

        (ops, hits)
    }

    fn draw_sidebar(&self, ops: &mut Vec<DrawOp>, hits: &mut Vec<HitRect>, sw: i32, h: i32) {
        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w: sw,
            h,
            color: BG_SIDEBAR,
        });
        ops.push(DrawOp::Line {
            x1: sw - 1,
            y1: 0,
            x2: sw - 1,
            y2: h,
            color: BORDER_HAIR,
        });

        draw_brand_mark(ops, 20, 20, 22);
        push_text(
            ops,
            52,
            19,
            132,
            24,
            "TaskGov",
            INK_PRIMARY,
            true,
            false,
            FontTier::Title,
            false,
        );

        let mut ny = 76;
        let decisions_len = self.decisions().len();
        for view in GuiView::ALL {
            let active = self.active_view == view;
            if active {
                ops.push(DrawOp::RoundRect {
                    x: 12,
                    y: ny,
                    w: sw - 24,
                    h: 34,
                    radius: 8,
                    fill: Some(BG_ELEVATED),
                    stroke: None,
                });
            }
            push_text(
                ops,
                24,
                ny + 7,
                sw - 72,
                20,
                view.label(),
                if active { INK_PRIMARY } else { INK_SECONDARY },
                false,
                false,
                FontTier::Body,
                false,
            );
            if view == GuiView::Activity && decisions_len > 0 {
                push_text(
                    ops,
                    sw - 58,
                    ny + 8,
                    36,
                    18,
                    &decisions_len.to_string(),
                    INK_MUTED,
                    false,
                    true,
                    FontTier::Small,
                    true,
                );
            }
            hits.push(HitRect {
                x: 12,
                y: ny,
                w: sw - 24,
                h: 34,
                target: HitTarget::SelectView(view),
            });
            ny += 40;
        }

        // Bottom quiet connection indicator + Welcome guide link.
        let link_text = match &self.backend {
            GuiBackend::ServiceClient {
                connected: true, ..
            } => "Background service",
            GuiBackend::ServiceClient {
                connected: false, ..
            } => "Service disconnected",
            GuiBackend::Standalone { .. } => "Standalone mode",
        };
        let link_col = match &self.backend {
            GuiBackend::ServiceClient {
                connected: false, ..
            } => SIGNAL_RED,
            _ => INK_MUTED,
        };
        push_text(
            ops,
            20,
            h - 68,
            sw - 40,
            18,
            link_text,
            link_col,
            false,
            false,
            FontTier::Small,
            false,
        );
        draw_button(
            ops,
            hits,
            14,
            h - 44,
            sw - 28,
            30,
            "Welcome guide",
            BG_SIDEBAR,
            BORDER_HAIR,
            INK_SECONDARY,
            HitTarget::OpenWelcome,
        );
    }

    fn draw_header(&self, ops: &mut Vec<DrawOp>, hits: &mut Vec<HitRect>, x: i32, w: i32) {
        let left_x = x + 28;
        push_text(
            ops,
            left_x,
            18,
            220,
            28,
            self.active_view.label(),
            INK_PRIMARY,
            true,
            false,
            FontTier::Title,
            false,
        );

        let fg_name = self.snapshot.sample.foreground_pid.and_then(|pid| {
            self.snapshot
                .processes
                .iter()
                .find(|p| p.identity.pid == pid)
                .map(|p| truncate_str(&p.name, 26))
        });
        let sub = if !self.toast.is_empty() {
            self.toast.clone()
        } else if let Some(fg) = fg_name {
            format!("Active window: {fg}")
        } else {
            String::new()
        };
        if !sub.is_empty() {
            push_text(
                ops,
                left_x,
                46,
                420,
                18,
                &sub,
                INK_MUTED,
                false,
                false,
                FontTier::Small,
                false,
            );
        }

        // Right controls: ONE filled primary button + contextual quiet secondary buttons.
        let right_edge = x + w - 28;
        let is_enforcing = !self.is_dry_run();
        let prim_w = if is_enforcing { 148 } else { 156 };
        let prim_x = right_edge - prim_w;
        draw_button(
            ops,
            hits,
            prim_x,
            20,
            prim_w,
            34,
            if is_enforcing {
                "Pause protection"
            } else {
                "Enable protection"
            },
            if is_enforcing { SIGNAL_RED } else { PRIMARY_BG },
            if is_enforcing { SIGNAL_RED } else { PRIMARY_BG },
            if is_enforcing {
                SIGNAL_RED_INK
            } else {
                PRIMARY_INK
            },
            HitTarget::ToggleMode,
        );

        let pause_w = 84;
        let pause_x = prim_x - 10 - pause_w;
        draw_button(
            ops,
            hits,
            pause_x,
            20,
            pause_w,
            34,
            if self.paused { "Resume" } else { "Pause" },
            if self.paused { BG_ELEVATED } else { BG_CANVAS },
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

        // Show `Restore defaults` ONLY when protection is active or restraints exist.
        if is_enforcing || self.active_restraints > 0 || self.enforced_restraints > 0 {
            let rest_w = 138;
            let rest_x = pause_x - 10 - rest_w;
            draw_button(
                ops,
                hits,
                rest_x,
                20,
                rest_w,
                34,
                "Restore defaults",
                BG_CANVAS,
                BORDER_HAIR,
                INK_SECONDARY,
                HitTarget::RestoreAll,
            );
        }
    }

    fn draw_processes_view(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        // Compact borderless 4-metric summary strip (zero nested boxes).
        let s = self.snapshot.sample;
        let ram_used = s.used_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let ram_tot = s.total_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let gpu_txt = s
            .gpu_percent
            .map(|p| format!("{p:.1}%"))
            .unwrap_or_else(|| "Unavailable".into());
        let (resp_txt, resp_alert) = s
            .conformal_latency
            .map(|c| {
                (
                    format!("{:.1} ms", c.conformal_upper_ms),
                    c.conformal_upper_ms > c.budget_ms,
                )
            })
            .unwrap_or_else(|| ("—".into(), false));

        let col_w = w / 4;
        let metrics = [
            (
                "CPU",
                format!("{:.1}%", s.total_cpu_percent),
                s.total_cpu_percent >= 80.0,
            ),
            (
                "Memory",
                format!("{ram_used:.1} / {ram_tot:.1} GB"),
                s.memory_load_percent >= 85,
            ),
            ("GPU", gpu_txt, s.gpu_percent.unwrap_or(0.0) >= 80.0),
            ("Response time", resp_txt, resp_alert),
        ];
        for (i, (lbl, val, alert)) in metrics.iter().enumerate() {
            let mx = x + (i as i32) * col_w;
            push_text(
                ops,
                mx,
                y,
                col_w - 16,
                18,
                lbl,
                INK_MUTED,
                false,
                false,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                mx,
                y + 20,
                col_w - 16,
                30,
                val,
                if *alert { SIGNAL_RED } else { INK_PRIMARY },
                true,
                true,
                FontTier::Title,
                false,
            );
        }

        // Dominant element: full-width clickable process table.
        let tbl_y = y + 66;
        let drawer_h = if self.selected_pid.is_some() { 84 } else { 0 };
        let tbl_h = (h - 66 - drawer_h - if drawer_h > 0 { 12 } else { 0 }).max(180);

        let col_chev_w = 22;
        let col_status_w = 88;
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

        // Sortable header buttons (body UI font, subtle underline rule).
        let hdrs: [(i32, i32, &str, Option<GuiSort>, bool); 6] = [
            (
                col_name_x,
                col_name_w,
                "Process",
                Some(GuiSort::Name),
                false,
            ),
            (col_pid_x, col_pid_w, "PID", Some(GuiSort::Pid), true),
            (col_cpu_x, col_cpu_w, "CPU", Some(GuiSort::Cpu), true),
            (col_mem_x, col_mem_w, "Memory", Some(GuiSort::Memory), true),
            (col_disk_x, col_disk_w, "Disk", Some(GuiSort::DiskIo), true),
            (col_status_x, col_status_w, "Status", None, true),
        ];
        for (hx, hw, label, sort_opt, right) in hdrs {
            let is_sorted = sort_opt == Some(self.sort_by);
            let txt = if is_sorted {
                format!("{label} v")
            } else {
                label.to_string()
            };
            push_text(
                ops,
                hx,
                tbl_y + 4,
                hw,
                22,
                &txt,
                if is_sorted { INK_PRIMARY } else { INK_MUTED },
                false,
                false,
                FontTier::Small,
                right,
            );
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
            color: BORDER_HAIR,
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
            let selected = self.selected_pid == Some(p.identity.pid);
            if selected {
                ops.push(DrawOp::RoundRect {
                    x,
                    y: ry,
                    w,
                    h: row_h - 2,
                    radius: 6,
                    fill: Some(BG_ELEVATED),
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

            // Never change font weight on selection (zero layout shift).
            push_text(
                ops,
                col_name_x,
                ry + 4,
                col_name_w,
                20,
                &truncate_str(&p.name, 34),
                INK_PRIMARY,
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
                INK_MUTED,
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
                if is_exc { SIGNAL_RED } else { INK_PRIMARY },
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
                INK_SECONDARY,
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
                INK_MUTED,
                false,
                true,
                FontTier::Body,
                true,
            );

            // Exception-only badges (zero badges for ordinary processes!).
            if is_exc {
                ops.push(DrawOp::RoundRect {
                    x: col_status_x + 12,
                    y: ry + 4,
                    w: col_status_w - 12,
                    h: 20,
                    radius: 5,
                    fill: Some(SIGNAL_RED_BG),
                    stroke: None,
                });
                push_text_centered(
                    ops,
                    col_status_x + 12,
                    ry + 4,
                    col_status_w - 12,
                    20,
                    "High load",
                    SIGNAL_RED,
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
                    "Active",
                    INK_SECONDARY,
                    false,
                    false,
                    FontTier::Small,
                    true,
                );
            }

            // Visible pre-hover click cue (`>` chevron).
            push_text(
                ops,
                col_chev_x,
                ry + 4,
                col_chev_w - 4,
                20,
                ">",
                if selected { INK_PRIMARY } else { INK_MUTED },
                false,
                false,
                FontTier::Body,
                true,
            );
        }

        if show_more_h > 0 {
            let more_y = tbl_y + tbl_h - 32;
            draw_button(
                ops,
                hits,
                x,
                more_y,
                168,
                28,
                &format!("Show all ({})", sorted.len()),
                BG_SURFACE,
                BORDER_HAIR,
                INK_SECONDARY,
                HitTarget::ToggleShowMore,
            );
        }

        // Non-nested inline inspector drawer when a process row is selected.
        if let Some(pid) = self.selected_pid {
            if let Some(p) = self
                .snapshot
                .processes
                .iter()
                .find(|p| p.identity.pid == pid)
            {
                let dy = tbl_y + tbl_h + 12;
                ops.push(DrawOp::RoundRect {
                    x,
                    y: dy,
                    w,
                    h: drawer_h,
                    radius: 10,
                    fill: Some(BG_SURFACE),
                    stroke: Some(BORDER_HAIR),
                });
                push_text(
                    ops,
                    x + 18,
                    dy + 12,
                    w - 130,
                    22,
                    &format!("{}  (PID {})", p.name, p.identity.pid),
                    INK_PRIMARY,
                    true,
                    false,
                    FontTier::Body,
                    false,
                );
                let path_str = p
                    .image_path
                    .as_deref()
                    .unwrap_or("Protected or kernel process");
                push_text(
                    ops,
                    x + 18,
                    dy + 36,
                    w - 130,
                    18,
                    &truncate_str(path_str, 84),
                    INK_MUTED,
                    false,
                    true,
                    FontTier::Small,
                    false,
                );
                push_text(
                    ops,
                    x + 18,
                    dy + 56,
                    w - 130,
                    18,
                    &format!(
                        "Threads {}   Handles {}   Page faults {:.0}/s   Private {}",
                        p.thread_count,
                        p.handle_count,
                        p.page_fault_rate_per_sec,
                        fmt_mib(p.private_bytes)
                    ),
                    INK_SECONDARY,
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
                    "Close",
                    BG_SURFACE,
                    BORDER_HAIR,
                    INK_SECONDARY,
                    HitTarget::CloseInspector,
                );
            }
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

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_button(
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
        radius: 8,
        fill: Some(fill),
        stroke: Some(stroke),
    });
    push_text_centered(
        ops,
        x + 8,
        y,
        (w - 16).max(20),
        h,
        label,
        text_color,
        true,
        FontTier::Small,
    );
    hits.push(HitRect { x, y, w, h, target });
}
