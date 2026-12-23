//! Linear / Radix studio-grade collapsible sidebar rail (`236 px` expanded / `64 px` icon rail)
//! for `wtm gui` (`#![forbid(unsafe_code)]`).
//!
//! Renders top brand + collapse toggle, recessed Quick-Search pill (`/`), structured `Monitor`
//! and `System` navigation groups with pure monochrome tonal spring pill (zero harsh red vertical
//! seam), live Governor Pulse telemetry card, utility help link, and anchored bottom lab dock.

use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_brand_mark, push_text, push_text_centered};
use super::i18n::{strings, view_label, Locale};
use super::icons::{
    draw_globe_icon, draw_help_icon, draw_nav_icon, draw_pulse_star_icon, draw_search_icon,
    draw_sidebar_toggle_icon, draw_theme_icon,
};
use super::palette::blend_rgb;
use super::theme::{GuiView, HitRect, HitTarget};
use super::{GuiApp, GuiBackend};
use crate::format::fmt_mib;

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
                sw - 86,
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
                x: sw - 38,
                y: 60,
                w: 20,
                h: 20,
                radius: 5,
                fill: Some(pal.bg_elevated),
                stroke: Some(pal.border_subtle),
            });
            push_text_centered(
                ops,
                sw - 38,
                60,
                20,
                20,
                "/",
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

        // 4. Live Governor Pulse Card (real-time telemetry card tucked cleanly near sidebar bottom).
        if !collapsed && h >= 620 {
            let card_y = h - 210;
            let card_h = 96;
            ops.push(DrawOp::RoundRect {
                x: 12,
                y: card_y,
                w: sw - 24,
                h: card_h,
                radius: 10,
                fill: Some(pal.bg_surface),
                stroke: Some(pal.border_subtle),
            });
            let pulse_col = if !self.is_dry_run() {
                pal.signal_ok
            } else {
                pal.ink_muted
            };
            draw_pulse_star_icon(ops, 22, card_y + 11, pulse_col);
            push_text(
                ops,
                40,
                card_y + 10,
                sw - 62,
                16,
                t.sidebar_pulse_title,
                pal.ink_primary,
                true,
                false,
                FontTier::Small,
                false,
            );
            let q_line = self
                .snapshot
                .sample
                .conformal_latency
                .map(|c| match self.prefs.locale {
                    Locale::Vi => format!(
                        "Độ trễ q̂: {:.1} / {:.1} ms",
                        c.conformal_upper_ms, c.budget_ms
                    ),
                    Locale::En => format!(
                        "Latency q̂: {:.1} / {:.1} ms",
                        c.conformal_upper_ms, c.budget_ms
                    ),
                })
                .unwrap_or_else(|| match self.prefs.locale {
                    Locale::Vi => "Độ trễ q̂: đang đo...".into(),
                    Locale::En => "Latency q̂: measuring...".into(),
                });
            let mode_line = match self.prefs.locale {
                Locale::Vi => {
                    if self.is_dry_run() {
                        format!("Quan sát · {} kìm hãm", self.enforced_restraints)
                    } else {
                        format!("Bảo vệ · {} kìm hãm", self.enforced_restraints)
                    }
                }
                Locale::En => {
                    if self.is_dry_run() {
                        format!("Observe · {} restrained", self.enforced_restraints)
                    } else {
                        format!("Protect · {} restrained", self.enforced_restraints)
                    }
                }
            };
            let foot_line = format!(
                "UI {} · {} GDI",
                fmt_mib(self.ui_rss_bytes),
                self.ui_gdi_objects
            );
            for (idx, line) in [q_line, mode_line, foot_line].iter().enumerate() {
                let by = card_y + 34 + (idx as i32) * 21;
                ops.push(DrawOp::Circle {
                    cx: 26,
                    cy: by + 8,
                    r: 2,
                    fill: Some(pal.ink_muted),
                    stroke: None,
                });
                push_text(
                    ops,
                    36,
                    by,
                    sw - 56,
                    16,
                    line,
                    pal.ink_secondary,
                    false,
                    true,
                    FontTier::Small,
                    false,
                );
            }
        }

        // 5. Utility Link + Anchored Bottom Lab/Prefs Dock.
        let (dot_col, mode_short) = match &self.backend {
            GuiBackend::ServiceClient {
                connected: true, ..
            } => (pal.signal_ok, t.sidebar_svc_short),
            GuiBackend::ServiceClient {
                connected: false, ..
            } => (pal.signal_red, t.sidebar_offline_short),
            GuiBackend::Standalone { .. } => (pal.border_strong, t.sidebar_local_short),
        };

        if collapsed {
            self.draw_collapsed_sidebar_footer(ops, hits, h);
            return;
        }

        let guide_y = h - 106;
        let guide_hov = self.hovered_target == Some(HitTarget::OpenWelcome);
        if guide_hov {
            ops.push(DrawOp::RoundRect {
                x: 12,
                y: guide_y,
                w: sw - 24,
                h: 28,
                radius: 7,
                fill: Some(pal.bg_hover),
                stroke: None,
            });
        }
        draw_help_icon(
            ops,
            22,
            guide_y + 8,
            if guide_hov {
                pal.ink_primary
            } else {
                pal.ink_muted
            },
        );
        push_text(
            ops,
            40,
            guide_y + 6,
            sw - 58,
            16,
            t.welcome_guide,
            if guide_hov {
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
            x: 12,
            y: guide_y,
            w: sw - 24,
            h: 28,
            target: HitTarget::OpenWelcome,
        });

        let dock_y = h - 70;
        let dock_h = 58;
        ops.push(DrawOp::RoundRect {
            x: 12,
            y: dock_y,
            w: sw - 24,
            h: dock_h,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        ops.push(DrawOp::Circle {
            cx: 24,
            cy: dock_y + 16,
            r: 3,
            fill: Some(dot_col),
            stroke: None,
        });
        push_text(
            ops,
            34,
            dock_y + 8,
            96,
            16,
            "The Wiii Lab",
            pal.ink_primary,
            true,
            false,
            FontTier::Small,
            false,
        );
        push_text(
            ops,
            sw - 102,
            dock_y + 8,
            80,
            16,
            mode_short,
            pal.ink_muted,
            false,
            false,
            FontTier::Small,
            true,
        );

        let inner_w = sw - 36;
        let half_w = (inner_w - 6) / 2;
        let ctrl_y = dock_y + 28;
        let theme_hovered = self.hovered_target == Some(HitTarget::ToggleTheme);
        if theme_hovered {
            ops.push(DrawOp::RoundRect {
                x: 18,
                y: ctrl_y,
                w: half_w,
                h: 24,
                radius: 6,
                fill: Some(pal.bg_hover),
                stroke: None,
            });
        }
        draw_theme_icon(
            ops,
            pal.is_dark,
            24,
            ctrl_y + 6,
            if theme_hovered {
                pal.ink_primary
            } else {
                pal.ink_secondary
            },
        );
        push_text(
            ops,
            40,
            ctrl_y + 4,
            half_w - 24,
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
            x: 18,
            y: ctrl_y,
            w: half_w,
            h: 24,
            target: HitTarget::ToggleTheme,
        });

        let lang_x = 18 + half_w + 6;
        let lang_w = sw - 18 - lang_x;
        let lang_hovered = self.hovered_target == Some(HitTarget::ToggleLocale);
        if lang_hovered {
            ops.push(DrawOp::RoundRect {
                x: lang_x,
                y: ctrl_y,
                w: lang_w,
                h: 24,
                radius: 6,
                fill: Some(pal.bg_hover),
                stroke: None,
            });
        }
        draw_globe_icon(
            ops,
            lang_x + 8,
            ctrl_y + 6,
            if lang_hovered {
                pal.ink_primary
            } else {
                pal.ink_secondary
            },
        );
        push_text(
            ops,
            lang_x + 24,
            ctrl_y + 4,
            lang_w - 26,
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
            h: 24,
            target: HitTarget::ToggleLocale,
        });
    }

    fn draw_collapsed_sidebar_footer(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        h: i32,
    ) {
        let pal = self.palette();
        let guide_hov = self.hovered_target == Some(HitTarget::OpenWelcome);
        if guide_hov {
            ops.push(DrawOp::RoundRect {
                x: 14,
                y: h - 110,
                w: 36,
                h: 28,
                radius: 7,
                fill: Some(pal.bg_hover),
                stroke: None,
            });
        }
        draw_help_icon(
            ops,
            26,
            h - 102,
            if guide_hov {
                pal.ink_primary
            } else {
                pal.ink_muted
            },
        );
        hits.push(HitRect {
            x: 14,
            y: h - 110,
            w: 36,
            h: 28,
            target: HitTarget::OpenWelcome,
        });

        let th_hov = self.hovered_target == Some(HitTarget::ToggleTheme);
        if th_hov {
            ops.push(DrawOp::RoundRect {
                x: 14,
                y: h - 76,
                w: 36,
                h: 28,
                radius: 7,
                fill: Some(pal.bg_hover),
                stroke: None,
            });
        }
        draw_theme_icon(
            ops,
            pal.is_dark,
            26,
            h - 68,
            if th_hov {
                pal.ink_primary
            } else {
                pal.ink_secondary
            },
        );
        hits.push(HitRect {
            x: 14,
            y: h - 76,
            w: 36,
            h: 28,
            target: HitTarget::ToggleTheme,
        });

        let ln_hov = self.hovered_target == Some(HitTarget::ToggleLocale);
        ops.push(DrawOp::RoundRect {
            x: 14,
            y: h - 42,
            w: 36,
            h: 28,
            radius: 7,
            fill: Some(if ln_hov {
                pal.bg_elevated
            } else {
                pal.bg_surface
            }),
            stroke: Some(pal.border_subtle),
        });
        push_text_centered(
            ops,
            14,
            h - 42,
            36,
            28,
            self.prefs.locale.switch_label(),
            pal.ink_primary,
            true,
            FontTier::Small,
        );
        hits.push(HitRect {
            x: 14,
            y: h - 42,
            w: 36,
            h: 28,
            target: HitTarget::ToggleLocale,
        });
    }
}
