//! Calm desktop application shell (sidebar, top header, button helper) for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Renders perceptual OKLCH Light/Dark surfaces, bilingual VI/EN copy, precision geometric vector
//! icons, sliding closed-form spring navigation indicator, and tactile hover highlights.
//! View bodies live in [`super::processes`], [`super::views`], and [`super::welcome`].

use taskgov_sys::{DrawOp, FontTier, Rgb};

use super::charts::{draw_brand_mark, push_text, push_text_centered};
use super::i18n::{strings, view_label};
use super::icons::{draw_globe_icon, draw_nav_icon, draw_theme_icon};
use super::palette::blend_rgb;
use super::theme::{GuiOverlay, GuiView, HitRect, HitTarget};
use super::{GuiApp, GuiBackend};
use crate::format::truncate_str;

impl GuiApp {
    pub(super) fn build_frame(&self, width: i32, height: i32) -> (Vec<DrawOp>, Vec<HitRect>) {
        let mut ops = Vec::with_capacity(512);
        let mut hits = Vec::with_capacity(64);
        let w = width.max(920);
        let h = height.max(620);

        if let GuiOverlay::Welcome(stage) = self.overlay {
            self.draw_welcome_view(&mut ops, &mut hits, stage, w, h);
            return (ops, hits);
        }

        let pal = self.palette();
        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w,
            h,
            color: pal.bg_canvas,
        });

        let sidebar_w = 216;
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
            GuiView::Analytics => {
                self.draw_analytics_view(&mut ops, content_x, content_y, content_w, content_h)
            }
            GuiView::Activity => self.draw_activity_view(
                &mut ops, &mut hits, content_x, content_y, content_w, content_h,
            ),
            GuiView::Ports => self.draw_ports_view(
                &mut ops, &mut hits, content_x, content_y, content_w, content_h,
            ),
            GuiView::Diagnostics => {
                self.draw_diagnostics_view(&mut ops, content_x, content_y, content_w, content_h)
            }
        }

        (ops, hits)
    }

    fn draw_sidebar(&self, ops: &mut Vec<DrawOp>, hits: &mut Vec<HitRect>, sw: i32, h: i32) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);

        // Pure Linear / Fluent 2 tonal elevation: zero vertical 3D border seam on the sidebar.
        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w: sw,
            h,
            color: pal.bg_sidebar,
        });

        draw_brand_mark(
            ops,
            &pal,
            16,
            15,
            32,
            !self.is_dry_run(),
            self.motion.neko_load.value() as f32,
            self.paused,
        );
        push_text(
            ops,
            54,
            13,
            142,
            24,
            "TaskGov",
            pal.ink_primary,
            true,
            false,
            FontTier::Title,
            false,
        );
        push_text(
            ops,
            54,
            35,
            142,
            16,
            "The Wiii Lab",
            pal.ink_muted,
            false,
            false,
            FontTier::Small,
            false,
        );

        // Sliding closed-form spring pill indicator gliding smoothly across navigation items.
        let pill_y = self.motion.nav_pill_y.value().round() as i32;
        ops.push(DrawOp::RoundRect {
            x: 12,
            y: pill_y,
            w: sw - 24,
            h: 32,
            radius: 8,
            fill: Some(pal.bg_elevated),
            stroke: None,
        });
        ops.push(DrawOp::RoundRect {
            x: 14,
            y: pill_y + 7,
            w: 3,
            h: 18,
            radius: 1,
            fill: Some(pal.signal_red),
            stroke: None,
        });

        let decisions_len = self.decisions_len();
        let mut ny = 70;
        for view in GuiView::ALL {
            let active = self.active_view == view;
            let hovered = self.hovered_target == Some(HitTarget::SelectView(view)) && !active;
            if hovered {
                let hcol = blend_rgb(
                    pal.bg_sidebar,
                    pal.bg_hover,
                    self.motion.hover_blend.value(),
                );
                ops.push(DrawOp::RoundRect {
                    x: 12,
                    y: ny,
                    w: sw - 24,
                    h: 32,
                    radius: 8,
                    fill: Some(hcol),
                    stroke: None,
                });
            }

            let icon_col = if active || hovered {
                pal.ink_primary
            } else {
                pal.ink_muted
            };
            draw_nav_icon(ops, view, 24, ny + 9, icon_col);
            push_text(
                ops,
                46,
                ny + 6,
                sw - 96,
                20,
                view_label(view, self.prefs.locale),
                if active || hovered {
                    pal.ink_primary
                } else {
                    pal.ink_secondary
                },
                false,
                false,
                FontTier::Body,
                false,
            );
            if view == GuiView::Activity && decisions_len > 0 {
                push_text(
                    ops,
                    sw - 54,
                    ny + 7,
                    34,
                    18,
                    &decisions_len.to_string(),
                    pal.ink_muted,
                    false,
                    true,
                    FontTier::Small,
                    true,
                );
            } else if view == GuiView::Ports && !self.ports_cache.is_empty() {
                push_text(
                    ops,
                    sw - 54,
                    ny + 7,
                    34,
                    18,
                    &self.filtered_ports().len().to_string(),
                    pal.ink_muted,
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
                h: 32,
                target: HitTarget::SelectView(view),
            });
            ny += 36;
        }

        let link_text = match &self.backend {
            GuiBackend::ServiceClient {
                connected: true, ..
            } => t.conn_service,
            GuiBackend::ServiceClient {
                connected: false, ..
            } => t.conn_disconnected,
            GuiBackend::Standalone { .. } => t.conn_standalone,
        };
        let (dot_col, link_col) = match &self.backend {
            GuiBackend::ServiceClient {
                connected: true, ..
            } => (pal.signal_ok, pal.ink_muted),
            GuiBackend::ServiceClient {
                connected: false, ..
            } => (pal.signal_red, pal.signal_red),
            GuiBackend::Standalone { .. } => (pal.border_strong, pal.ink_muted),
        };
        ops.push(DrawOp::Circle {
            cx: 22,
            cy: h - 98,
            r: 3,
            fill: Some(dot_col),
            stroke: None,
        });
        push_text(
            ops,
            32,
            h - 106,
            sw - 46,
            18,
            link_text,
            link_col,
            false,
            false,
            FontTier::Small,
            false,
        );

        // Borderless ghost sidebar footer controls (soft tonal hover pill only, zero 3D outlines).
        let half_w = (sw - 34) / 2;
        let ctrl_y = h - 78;
        let theme_hovered = self.hovered_target == Some(HitTarget::ToggleTheme);
        if theme_hovered {
            ops.push(DrawOp::RoundRect {
                x: 14,
                y: ctrl_y,
                w: half_w,
                h: 28,
                radius: 7,
                fill: Some(pal.bg_hover),
                stroke: None,
            });
        }
        draw_theme_icon(
            ops,
            pal.is_dark,
            24,
            ctrl_y + 8,
            if theme_hovered {
                pal.ink_primary
            } else {
                pal.ink_secondary
            },
        );
        push_text(
            ops,
            42,
            ctrl_y + 6,
            half_w - 32,
            16,
            if pal.is_dark {
                t.theme_light_short
            } else {
                t.theme_dark_short
            },
            if theme_hovered {
                pal.ink_primary
            } else {
                pal.ink_secondary
            },
            false,
            false,
            FontTier::Small,
            false,
        );
        hits.push(HitRect {
            x: 14,
            y: ctrl_y,
            w: half_w,
            h: 28,
            target: HitTarget::ToggleTheme,
        });

        let lang_x = 14 + half_w + 6;
        let lang_w = sw - 14 - lang_x;
        let lang_hovered = self.hovered_target == Some(HitTarget::ToggleLocale);
        if lang_hovered {
            ops.push(DrawOp::RoundRect {
                x: lang_x,
                y: ctrl_y,
                w: lang_w,
                h: 28,
                radius: 7,
                fill: Some(pal.bg_hover),
                stroke: None,
            });
        }
        draw_globe_icon(
            ops,
            lang_x + 12,
            ctrl_y + 8,
            if lang_hovered {
                pal.ink_primary
            } else {
                pal.ink_secondary
            },
        );
        push_text(
            ops,
            lang_x + 30,
            ctrl_y + 6,
            lang_w - 36,
            16,
            self.prefs.locale.switch_label(),
            if lang_hovered {
                pal.ink_primary
            } else {
                pal.ink_secondary
            },
            true,
            false,
            FontTier::Small,
            false,
        );
        hits.push(HitRect {
            x: lang_x,
            y: ctrl_y,
            w: lang_w,
            h: 28,
            target: HitTarget::ToggleLocale,
        });

        let guide_hovered = self.hovered_target == Some(HitTarget::OpenWelcome);
        draw_ghost_button(
            ops,
            hits,
            14,
            h - 42,
            sw - 28,
            28,
            t.welcome_guide,
            if guide_hovered {
                Some(pal.bg_hover)
            } else {
                None
            },
            if guide_hovered {
                pal.ink_primary
            } else {
                pal.ink_muted
            },
            HitTarget::OpenWelcome,
        );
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
