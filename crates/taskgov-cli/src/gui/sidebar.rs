//! Linear / Radix studio-grade collapsible sidebar rail (`236 px` expanded / `64 px` icon rail)
//! for `wtm gui` (`#![forbid(unsafe_code)]`).
//!
//! Renders top brand + collapse toggle, recessed Quick-Search pill (`/`), structured `Monitor`
//! and `System` navigation groups with pure monochrome tonal spring pill (zero harsh red vertical
//! seam), live Governor Pulse telemetry card, utility help link, and anchored bottom lab dock.

use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_brand_mark, push_text, push_text_centered};
use super::i18n::{strings, view_label};
use super::icons::{draw_nav_icon, draw_search_icon, draw_sidebar_toggle_icon};
use super::palette::blend_rgb;
use super::theme::{GuiView, HitRect, HitTarget};
use super::GuiApp;

impl GuiApp {
    pub(super) fn draw_sidebar(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        sw: i32,
        h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let collapsed = self.sidebar_collapsed;

        // Pure Linear / Radix tonal elevation: zero vertical 3D border seam on the sidebar.
        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w: sw,
            h,
            color: pal.bg_sidebar,
        });

        // 1. Top Brand Rail + Sidebar Collapse Toggle (`[| ]`).
        if collapsed {
            draw_brand_mark(
                ops,
                &pal,
                19,
                14,
                26,
                !self.is_dry_run(),
                self.motion.neko_load.value() as f32,
                self.paused,
            );
            hits.push(HitRect {
                x: 10,
                y: 10,
                w: 44,
                h: 34,
                target: HitTarget::ToggleSidebar,
            });
        } else {
            draw_brand_mark(
                ops,
                &pal,
                14,
                14,
                26,
                !self.is_dry_run(),
                self.motion.neko_load.value() as f32,
                self.paused,
            );
            push_text(
                ops,
                48,
                15,
                sw - 92,
                24,
                "TaskGov",
                pal.ink_primary,
                true,
                false,
                FontTier::Body,
                false,
            );
            let tog_x = sw - 38;
            let tog_hov = self.hovered_target == Some(HitTarget::ToggleSidebar);
            if tog_hov {
                ops.push(DrawOp::RoundRect {
                    x: tog_x,
                    y: 13,
                    w: 26,
                    h: 26,
                    radius: 6,
                    fill: Some(pal.bg_hover),
                    stroke: None,
                });
            }
            draw_sidebar_toggle_icon(
                ops,
                tog_x + 6,
                19,
                if tog_hov {
                    pal.ink_primary
                } else {
                    pal.ink_muted
                },
            );
            hits.push(HitRect {
                x: tog_x,
                y: 13,
                w: 26,
                h: 26,
                target: HitTarget::ToggleSidebar,
            });
        }

        // 2. Recessed Quick-Search Trigger (`Search...   /`) matching Linear / Radix rail.
        let search_hov = self.hovered_target == Some(HitTarget::SidebarQuickSearch);
        if collapsed {
            ops.push(DrawOp::RoundRect {
                x: 14,
                y: 54,
                w: 36,
                h: 32,
                radius: 8,
                fill: Some(if search_hov {
                    pal.bg_hover
                } else {
                    pal.bg_canvas
                }),
                stroke: Some(pal.border_subtle),
            });
            draw_search_icon(
                ops,
                26,
                64,
                if search_hov {
                    pal.ink_primary
                } else {
                    pal.ink_muted
                },
            );
            hits.push(HitRect {
                x: 14,
                y: 54,
                w: 36,
                h: 32,
                target: HitTarget::SidebarQuickSearch,
            });
        } else {
            ops.push(DrawOp::RoundRect {
                x: 12,
                y: 54,
                w: sw - 24,
                h: 32,
                radius: 8,
                fill: Some(if search_hov {
                    pal.bg_hover
                } else {
                    pal.bg_canvas
                }),
                stroke: Some(pal.border_subtle),
            });
            draw_search_icon(
                ops,
                22,
                64,
                if search_hov {
                    pal.ink_primary
                } else {
                    pal.ink_muted
                },
            );
            push_text(
                ops,
                40,
                61,
                sw - 108,
                18,
                t.sidebar_search,
                if search_hov {
                    pal.ink_secondary
                } else {
                    pal.ink_muted
                },
                false,
                false,
                FontTier::Small,
                false,
            );
            ops.push(DrawOp::RoundRect {
                x: sw - 62,
                y: 60,
                w: 44,
                h: 20,
                radius: 5,
                fill: Some(pal.bg_elevated),
                stroke: Some(pal.border_subtle),
            });
            push_text_centered(
                ops,
                sw - 62,
                60,
                44,
                20,
                "Ctrl+K",
                pal.ink_muted,
                false,
                FontTier::Small,
            );
            hits.push(HitRect {
                x: 12,
                y: 54,
                w: sw - 24,
                h: 32,
                target: HitTarget::SidebarQuickSearch,
            });
        }

        // 3. Structured Grouped Navigation (`Monitor` + `System`) with pure monochrome active pill.
        if collapsed {
            ops.push(DrawOp::Line {
                x1: 20,
                y1: 212,
                x2: sw - 20,
                y2: 212,
                color: pal.border_subtle,
            });
        } else {
            push_text(
                ops,
                20,
                94,
                sw - 36,
                16,
                t.nav_section_monitor,
                pal.ink_muted,
                false,
                false,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                20,
                208,
                sw - 36,
                16,
                t.nav_section_system,
                pal.ink_muted,
                false,
                false,
                FontTier::Small,
                false,
            );
        }

        let pill_y = self.motion.nav_pill_y.value().round() as i32;
        ops.push(DrawOp::RoundRect {
            x: 12,
            y: pill_y,
            w: sw - 24,
            h: 26,
            radius: 7,
            fill: Some(pal.bg_elevated),
            stroke: None,
        });

        let decisions_len = self.decisions_len();
        for view in GuiView::ALL {
            let ny = view.nav_pill_y().round() as i32;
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
                    h: 26,
                    radius: 7,
                    fill: Some(hcol),
                    stroke: None,
                });
            }

            let icon_col = if active || hovered {
                pal.ink_primary
            } else {
                pal.ink_muted
            };
            let ix = if collapsed { (sw - 14) / 2 } else { 22 };
            draw_nav_icon(ops, view, ix, ny + 6, icon_col);
            if !collapsed {
                push_text(
                    ops,
                    44,
                    ny + 4,
                    sw - 96,
                    18,
                    view_label(view, self.prefs.locale),
                    if active || hovered {
                        pal.ink_primary
                    } else {
                        pal.ink_secondary
                    },
                    active,
                    false,
                    FontTier::Small,
                    false,
                );
                if view == GuiView::Activity && decisions_len > 0 {
                    push_text(
                        ops,
                        sw - 54,
                        ny + 4,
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
                        ny + 4,
                        34,
                        18,
                        &self.filtered_ports().len().to_string(),
                        pal.ink_muted,
                        false,
                        true,
                        FontTier::Small,
                        true,
                    );
                } else if view == GuiView::WaitChains
                    && !self.snapshot.wct_dependency.deadlock_cycle_pids.is_empty()
                {
                    push_text(
                        ops,
                        sw - 54,
                        ny + 4,
                        34,
                        18,
                        &self
                            .snapshot
                            .wct_dependency
                            .deadlock_cycle_pids
                            .len()
                            .to_string(),
                        pal.signal_red,
                        true,
                        true,
                        FontTier::Small,
                        true,
                    );
                }
            }
            hits.push(HitRect {
                x: 12,
                y: ny,
                w: sw - 24,
                h: 26,
                target: HitTarget::SelectView(view),
            });
        }

        self.draw_sidebar_pulse_and_footer(ops, hits, sw, h);
    }
}
