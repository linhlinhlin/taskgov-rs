//! Recordly-inspired 2-step calm first-run Welcome & Setup view for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Supports OKLCH Light & Dark modes, bilingual VI/EN copy, spring-animated step indicator rail,
//! and instant theme/language switches directly inside the onboarding header.

use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_brand_mark, push_text, push_text_centered};
use super::draw::draw_button;
use super::i18n::{strings, Locale};
use super::icons::{draw_globe_icon, draw_theme_icon};
use super::theme::{HitRect, HitTarget, WelcomeStage};
use super::GuiApp;

impl GuiApp {
    pub(super) fn draw_welcome_view(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        stage: WelcomeStage,
        w: i32,
        h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);

        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w,
            h,
            color: pal.bg_canvas,
        });

        let card_w = 668.min(w - 48);
        let card_h = 468.min(h - 48);
        let cx = (w - card_w) / 2;
        let cy = (h - card_h) / 2;

        // Calm centered onboarding sheet (single outer hairline, zero nested card walls).
        ops.push(DrawOp::RoundRect {
            x: cx,
            y: cy,
            w: card_w,
            h: card_h,
            radius: 16,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_hair),
        });

        // Subtle architectural top header band inside sheet with quick Theme + VI/EN switches.
        ops.push(DrawOp::RoundRect {
            x: cx + 12,
            y: cy + 12,
            w: card_w - 24,
            h: 118,
            radius: 12,
            fill: Some(pal.bg_canvas),
            stroke: None,
        });
        draw_brand_mark(
            ops,
            &pal,
            cx + (card_w - 62) / 2,
            cy + 26,
            62,
            !self.is_dry_run(),
            self.motion.neko_load.value() as f32,
            self.paused,
        );
        push_text_centered(
            ops,
            cx + 44,
            cy + 94,
            card_w - 88,
            18,
            "The Wiii Lab",
            pal.ink_muted,
            false,
            FontTier::Small,
        );

        // Quick Theme + Language pills tucked quietly at top-right of banner.
        let lang_x = cx + card_w - 78;
        let top_btn_y = cy + 22;
        ops.push(DrawOp::RoundRect {
            x: lang_x,
            y: top_btn_y,
            w: 56,
            h: 26,
            radius: 6,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_hair),
        });
        draw_globe_icon(ops, lang_x + 8, top_btn_y + 7, pal.ink_secondary);
        push_text(
            ops,
            lang_x + 24,
            top_btn_y + 5,
            28,
            16,
            self.prefs.locale.switch_label(),
            pal.ink_primary,
            true,
            false,
            FontTier::Small,
            false,
        );
        hits.push(HitRect {
            x: lang_x,
            y: top_btn_y,
            w: 56,
            h: 26,
            target: HitTarget::ToggleLocale,
        });

        let theme_x = lang_x - 36;
        ops.push(DrawOp::RoundRect {
            x: theme_x,
            y: top_btn_y,
            w: 30,
            h: 26,
            radius: 6,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_hair),
        });
        draw_theme_icon(
            ops,
            pal.is_dark,
            theme_x + 9,
            top_btn_y + 7,
            pal.ink_primary,
        );
        hits.push(HitRect {
            x: theme_x,
            y: top_btn_y,
            w: 30,
            h: 26,
            target: HitTarget::ToggleTheme,
        });

        let body_x = cx + 44;
        let body_w = card_w - 88;
        let body_y = cy + 148;

        match stage {
            WelcomeStage::Intro => {
                push_text(
                    ops,
                    body_x,
                    body_y,
                    body_w,
                    34,
                    t.welcome_title_1,
                    pal.ink_primary,
                    true,
                    false,
                    FontTier::Hero,
                    false,
                );
                push_text(
                    ops,
                    body_x,
                    body_y + 42,
                    body_w,
                    22,
                    t.welcome_desc_1a,
                    pal.ink_secondary,
                    false,
                    false,
                    FontTier::Body,
                    false,
                );
                push_text(
                    ops,
                    body_x,
                    body_y + 64,
                    body_w,
                    22,
                    t.welcome_desc_1b,
                    pal.ink_secondary,
                    false,
                    false,
                    FontTier::Body,
                    false,
                );

                // Auto-detected live hardware facts (3 clean columns).
                let s = self.snapshot.sample;
                let ram_tot = s.total_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                let cores = self.topology_logical_count();
                let svc_txt = if self.is_service_client() {
                    t.fact_svc_connected
                } else {
                    t.fact_standalone_ready
                };
                let cores_val = match self.prefs.locale {
                    Locale::Vi => format!("{cores} luồng xử lý"),
                    Locale::En => format!("{cores} logical cores"),
                };

                let row_y = body_y + 114;
                ops.push(DrawOp::Line {
                    x1: body_x,
                    y1: row_y - 12,
                    x2: body_x + body_w,
                    y2: row_y - 12,
                    color: pal.border_hair,
                });
                let col_w = body_w / 3;
                let items = [
                    (t.fact_processor, cores_val),
                    (t.fact_memory, format!("{ram_tot:.1} GB RAM")),
                    (t.fact_engine, svc_txt.to_string()),
                ];
                for (i, (lbl, val)) in items.iter().enumerate() {
                    let ix = body_x + (i as i32) * col_w;
                    push_text(
                        ops,
                        ix,
                        row_y,
                        col_w - 12,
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
                        ix,
                        row_y + 22,
                        col_w - 12,
                        22,
                        val,
                        pal.ink_primary,
                        true,
                        false,
                        FontTier::Body,
                        false,
                    );
                }
            }
            WelcomeStage::Setup => {
                push_text(
                    ops,
                    body_x,
                    body_y,
                    body_w,
                    34,
                    t.welcome_title_2,
                    pal.ink_primary,
                    true,
                    false,
                    FontTier::Hero,
                    false,
                );
                push_text(
                    ops,
                    body_x,
                    body_y + 40,
                    body_w,
                    22,
                    t.welcome_desc_2,
                    pal.ink_secondary,
                    false,
                    false,
                    FontTier::Body,
                    false,
                );

                let r1_y = body_y + 84;
                let left_w = (body_w * 68) / 100;
                let act_x = body_x + left_w + 16;
                let act_w = body_w - left_w - 16;

                push_text(
                    ops,
                    body_x,
                    r1_y,
                    left_w,
                    22,
                    t.setup_prot_title,
                    pal.ink_primary,
                    true,
                    false,
                    FontTier::Body,
                    false,
                );
                push_text(
                    ops,
                    body_x,
                    r1_y + 24,
                    left_w,
                    20,
                    t.setup_prot_desc,
                    pal.ink_muted,
                    false,
                    false,
                    FontTier::Small,
                    false,
                );
                let is_enforcing = !self.is_dry_run();
                draw_button(
                    ops,
                    hits,
                    act_x,
                    r1_y + 4,
                    act_w,
                    36,
                    if is_enforcing {
                        t.mode_protect
                    } else {
                        t.mode_observe
                    },
                    if is_enforcing {
                        pal.signal_red_bg
                    } else {
                        pal.bg_elevated
                    },
                    if is_enforcing {
                        pal.signal_red
                    } else {
                        pal.border_strong
                    },
                    if is_enforcing {
                        pal.signal_red
                    } else {
                        pal.ink_primary
                    },
                    HitTarget::WelcomeToggleMode,
                );

                let r2_y = r1_y + 74;
                ops.push(DrawOp::Line {
                    x1: body_x,
                    y1: r2_y - 14,
                    x2: body_x + body_w,
                    y2: r2_y - 14,
                    color: pal.border_hair,
                });
                push_text(
                    ops,
                    body_x,
                    r2_y,
                    left_w,
                    22,
                    t.setup_svc_title,
                    pal.ink_primary,
                    true,
                    false,
                    FontTier::Body,
                    false,
                );
                push_text(
                    ops,
                    body_x,
                    r2_y + 24,
                    left_w,
                    20,
                    if self.is_service_client() {
                        t.setup_svc_connected
                    } else {
                        t.setup_svc_standalone
                    },
                    pal.ink_muted,
                    false,
                    false,
                    FontTier::Small,
                    false,
                );
                ops.push(DrawOp::RoundRect {
                    x: act_x,
                    y: r2_y + 4,
                    w: act_w,
                    h: 36,
                    radius: 8,
                    fill: Some(if self.is_service_client() {
                        pal.signal_ok_bg
                    } else {
                        pal.bg_elevated
                    }),
                    stroke: Some(if self.is_service_client() {
                        pal.signal_ok
                    } else {
                        pal.border_hair
                    }),
                });
                push_text_centered(
                    ops,
                    act_x + 8,
                    r2_y + 4,
                    act_w - 16,
                    36,
                    if self.is_service_client() {
                        t.chip_svc_active
                    } else {
                        t.chip_standalone
                    },
                    if self.is_service_client() {
                        pal.signal_ok
                    } else {
                        pal.ink_secondary
                    },
                    true,
                    FontTier::Small,
                );
            }
        }

        // Footer bar: quiet secondary action left, spring-morphed 2-dot rail center, ONE primary CTA right.
        let foot_y = cy + card_h - 62;
        match stage {
            WelcomeStage::Intro => {
                draw_button(
                    ops,
                    hits,
                    body_x,
                    foot_y,
                    92,
                    38,
                    t.skip,
                    pal.bg_surface,
                    pal.border_hair,
                    pal.ink_secondary,
                    HitTarget::WelcomeSkip,
                );
                draw_button(
                    ops,
                    hits,
                    body_x + body_w - 138,
                    foot_y,
                    138,
                    38,
                    t.continue_btn,
                    pal.primary_bg,
                    pal.primary_bg,
                    pal.primary_ink,
                    HitTarget::WelcomeNext,
                );
            }
            WelcomeStage::Setup => {
                draw_button(
                    ops,
                    hits,
                    body_x,
                    foot_y,
                    104,
                    38,
                    t.back_btn,
                    pal.bg_surface,
                    pal.border_hair,
                    pal.ink_secondary,
                    HitTarget::WelcomeBack,
                );
                draw_button(
                    ops,
                    hits,
                    body_x + body_w - 148,
                    foot_y,
                    148,
                    38,
                    t.open_taskgov,
                    pal.primary_bg,
                    pal.primary_bg,
                    pal.primary_ink,
                    HitTarget::WelcomeFinish,
                );
            }
        }

        // Spring-animated minimalist 2-step indicator rail (`welcome_slide in 0.0..=1.0`).
        let slide = self.motion.welcome_slide.value().clamp(0.0, 1.0);
        let dot_y = foot_y + 19;
        let dot_cx = cx + card_w / 2;
        let w0 = (16.0 - 10.0 * slide).round() as i32;
        let w1 = (6.0 + 10.0 * slide).round() as i32;
        let x0 = dot_cx - (w0 + 6 + w1) / 2;
        let x1 = x0 + w0 + 6;
        ops.push(DrawOp::RoundRect {
            x: x0,
            y: dot_y - 3,
            w: w0,
            h: 6,
            radius: 3,
            fill: Some(if slide < 0.5 {
                pal.ink_primary
            } else {
                pal.border_strong
            }),
            stroke: None,
        });
        ops.push(DrawOp::RoundRect {
            x: x1,
            y: dot_y - 3,
            w: w1,
            h: 6,
            radius: 3,
            fill: Some(if slide >= 0.5 {
                pal.ink_primary
            } else {
                pal.border_strong
            }),
            stroke: None,
        });
    }
}
