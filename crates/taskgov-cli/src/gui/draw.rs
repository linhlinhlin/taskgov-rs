//! Calm desktop application shell (frame routing, top header, button helpers) for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Sidebar rendering lives in [`super::sidebar`]; view bodies live in [`super::processes`],
//! [`super::analytics`], [`super::views`], and [`super::welcome`].

use taskgov_sys::{DrawOp, FontTier, Rgb};

use super::charts::{push_text, push_text_centered};
use super::i18n::{strings, view_label};
use super::theme::{GuiOverlay, GuiView, HitRect, HitTarget};
use super::GuiApp;
use crate::format::truncate_str;

impl GuiApp {
    pub(super) fn build_frame_into(
        &self,
        width: i32,
        height: i32,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
    ) {
        ops.clear();
        hits.clear();
        let w = width.max(920);
        let h = height.max(620);

        if let GuiOverlay::Welcome(stage) = self.overlay {
            self.draw_welcome_view(ops, hits, stage, w, h);
            return;
        }

        let pal = self.palette();
        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w,
            h,
            color: pal.bg_canvas,
        });

        let sidebar_w = if self.sidebar_collapsed { 64 } else { 236 };
        self.draw_sidebar(ops, hits, sidebar_w, h);

        let main_x = sidebar_w;
        let main_w = w - sidebar_w;
        self.draw_header(ops, hits, main_x, main_w);

        let content_x = main_x + 28;
        let content_y = 74;
        let content_w = main_w - 56;
        let content_h = (h - content_y - 24).max(240);

        match self.active_view {
            GuiView::Processes => {
                self.draw_processes_view(ops, hits, content_x, content_y, content_w, content_h)
            }
            GuiView::Performance => {
                self.draw_performance_view(ops, content_x, content_y, content_w, content_h)
            }
            GuiView::Analytics => {
                self.draw_analytics_view(ops, content_x, content_y, content_w, content_h)
            }
            GuiView::WaitChains => {
                self.draw_wait_chains_view(ops, hits, content_x, content_y, content_w, content_h)
            }
            GuiView::Startup => {
                self.draw_startup_view(ops, hits, content_x, content_y, content_w, content_h)
            }
            GuiView::Services => {
                self.draw_services_view(ops, hits, content_x, content_y, content_w, content_h)
            }
            GuiView::Activity => {
                self.draw_activity_view(ops, hits, content_x, content_y, content_w, content_h)
            }
            GuiView::Ports => {
                self.draw_ports_view(ops, hits, content_x, content_y, content_w, content_h)
            }
            GuiView::Diagnostics => {
                self.draw_diagnostics_view(ops, content_x, content_y, content_w, content_h)
            }
        }

        if self.overlay.is_palette() {
            hits.clear();
            self.draw_command_palette(ops, hits, w, h);
        }
    }

    fn draw_header(&self, ops: &mut Vec<DrawOp>, hits: &mut Vec<HitRect>, x: i32, w: i32) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let left_x = x + 28;
        let right_edge = x + w - 28;
        let is_enforcing = !self.is_dry_run();
        let show_restore = is_enforcing
            || self.active_restraints > 0
            || self.enforced_restraints > 0
            || !self.manual_restrained_pids.is_empty();
        let prim_w = if is_enforcing { 156 } else { 152 };
        let prim_x = right_edge - prim_w;
        let pause_w = 96;
        let pause_x = prim_x - 10 - pause_w;
        let rest_w = 158;
        let rest_x = pause_x - 10 - rest_w;
        let leftmost_btn_x = if show_restore { rest_x } else { pause_x };
        // Clamp title & subtitle widths against the leftmost button so zero overlap occurs at 920px.
        let avail_left_w = (leftmost_btn_x - left_x - 16).max(140);

        push_text(
            ops,
            left_x,
            18,
            avail_left_w.min(240),
            28,
            view_label(self.active_view, self.prefs.locale),
            pal.ink_primary,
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
            format!("{} {fg}", t.active_window_prefix)
        } else {
            String::new()
        };
        if !sub.is_empty() {
            let sub_col = if !self.toast.is_empty() {
                if self.toast_ok {
                    pal.signal_ok
                } else {
                    pal.signal_red
                }
            } else {
                pal.ink_muted
            };
            push_text(
                ops,
                left_x,
                46,
                avail_left_w,
                18,
                &sub,
                sub_col,
                !self.toast.is_empty(),
                false,
                FontTier::Small,
                false,
            );
        }

        draw_button(
            ops,
            hits,
            prim_x,
            20,
            prim_w,
            34,
            if is_enforcing {
                t.pause_protection
            } else {
                t.enable_protection
            },
            if is_enforcing {
                pal.signal_btn_bg
            } else {
                pal.primary_bg
            },
            if is_enforcing {
                pal.signal_btn_bg
            } else {
                pal.primary_bg
            },
            if is_enforcing {
                pal.signal_red_ink
            } else {
                pal.primary_ink
            },
            HitTarget::ToggleMode,
        );

        let pause_hov = self.hovered_target == Some(HitTarget::TogglePause);
        draw_button(
            ops,
            hits,
            pause_x,
            20,
            pause_w,
            34,
            if self.paused { t.resume } else { t.pause },
            if self.paused || pause_hov {
                pal.bg_elevated
            } else {
                pal.bg_surface
            },
            if self.paused {
                pal.border_hair
            } else {
                pal.border_subtle
            },
            if self.paused || pause_hov {
                pal.ink_primary
            } else {
                pal.ink_secondary
            },
            HitTarget::TogglePause,
        );

        if show_restore {
            let rest_hov = self.hovered_target == Some(HitTarget::RestoreAll);
            draw_button(
                ops,
                hits,
                rest_x,
                20,
                rest_w,
                34,
                t.restore_defaults,
                if rest_hov {
                    pal.bg_elevated
                } else {
                    pal.bg_surface
                },
                pal.border_subtle,
                if rest_hov {
                    pal.ink_primary
                } else {
                    pal.ink_secondary
                },
                HitTarget::RestoreAll,
            );
        }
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

/// Borderless ghost button revealing a flat tonal pill only when active/hovered (zero 3D edges).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_ghost_button(
    ops: &mut Vec<DrawOp>,
    hits: &mut Vec<HitRect>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    label: &str,
    fill: Option<Rgb>,
    text_color: Rgb,
    target: HitTarget,
) {
    if let Some(bg) = fill {
        ops.push(DrawOp::RoundRect {
            x,
            y,
            w,
            h,
            radius: 7,
            fill: Some(bg),
            stroke: None,
        });
    }
    push_text_centered(
        ops,
        x + 6,
        y,
        (w - 12).max(16),
        h,
        label,
        text_color,
        fill.is_some(),
        FontTier::Small,
    );
    hits.push(HitRect { x, y, w, h, target });
}
