//! Recordly-inspired 2-step calm first-run Welcome & Setup view for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Step 1 introduces TaskGov with real auto-detected hardware facts; Step 2 lets the user choose
//! protection mode and inspect background service readiness with one primary action per step.

use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_brand_mark, push_text, push_text_centered};
use super::draw::draw_button;
use super::theme::{
    HitRect, HitTarget, WelcomeStage, BG_CANVAS, BG_ELEVATED, BG_SURFACE, BORDER_HAIR,
    BORDER_STRONG, INK_MUTED, INK_PRIMARY, INK_SECONDARY, PRIMARY_BG, PRIMARY_INK, SIGNAL_OK,
    SIGNAL_OK_BG, SIGNAL_RED, SIGNAL_RED_BG,
};
use super::GuiApp;

impl GuiApp {
    pub(super) fn draw_welcome_view(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        w: i32,
        h: i32,
    ) {
        ops.push(DrawOp::FillRect {
            x: 0,
            y: 0,
            w,
            h,
            color: BG_CANVAS,
        });

        let card_w = 640.min(w - 48);
        let card_h = 460.min(h - 48);
        let cx = (w - card_w) / 2;
        let cy = (h - card_h) / 2;

        // Calm centered onboarding sheet (single outer hairline, zero nested card walls).
        ops.push(DrawOp::RoundRect {
            x: cx,
            y: cy,
            w: card_w,
            h: card_h,
            radius: 16,
            fill: Some(BG_SURFACE),
            stroke: Some(BORDER_HAIR),
        });

        // Subtle architectural top header band inside sheet.
        ops.push(DrawOp::RoundRect {
            x: cx + 12,
            y: cy + 12,
            w: card_w - 24,
            h: 112,
            radius: 12,
            fill: Some(BG_CANVAS),
            stroke: None,
        });
        draw_brand_mark(ops, cx + (card_w - 42) / 2, cy + 46, 42);

        let body_x = cx + 44;
        let body_w = card_w - 88;
        let body_y = cy + 148;

        match self.welcome_stage {
            WelcomeStage::Intro => {
                push_text(
                    ops,
                    body_x,
                    body_y,
                    body_w,
                    34,
                    "Welcome to TaskGov",
                    INK_PRIMARY,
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
                    "Keeps your active window responsive when background builds, video exports,",
                    INK_SECONDARY,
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
                    "or updates saturate your CPU — with automatic full restoration on exit.",
                    INK_SECONDARY,
                    false,
                    false,
                    FontTier::Body,
                    false,
                );

                // Auto-detected live hardware facts (3 clean columns, no decorative icons).
                let s = self.snapshot.sample;
                let ram_tot = s.total_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                let cores = self.topology_logical_count();
                let svc_txt = if self.is_service_client() {
                    "Service connected"
                } else {
                    "Standalone ready"
                };

                let row_y = body_y + 114;
                ops.push(DrawOp::Line {
                    x1: body_x,
                    y1: row_y - 12,
                    x2: body_x + body_w,
                    y2: row_y - 12,
                    color: BORDER_HAIR,
                });
                let col_w = body_w / 3;
                let items = [
                    ("Processor", format!("{cores} logical cores")),
                    ("Memory", format!("{ram_tot:.1} GB RAM")),
                    ("Engine", svc_txt.to_string()),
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
                        INK_MUTED,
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
                        INK_PRIMARY,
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
                    "Choose how TaskGov runs",
                    INK_PRIMARY,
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
                    "You can switch modes or restore default priorities at any time.",
                    INK_SECONDARY,
                    false,
                    false,
                    FontTier::Body,
                    false,
                );

                // Row 1: Automatic Protection toggle (Recordly 2-column row cadence).
                let r1_y = body_y + 84;
                let left_w = (body_w * 58) / 100;
                let act_x = body_x + left_w + 16;
                let act_w = body_w - left_w - 16;

                push_text(
                    ops,
                    body_x,
                    r1_y,
                    left_w,
                    22,
                    "Background protection",
                    INK_PRIMARY,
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
                    "Lower heavy background tasks when active apps need CPU.",
                    INK_MUTED,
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
                        "Protect active apps"
                    } else {
                        "Observe only"
                    },
                    if is_enforcing {
                        SIGNAL_RED_BG
                    } else {
                        BG_ELEVATED
                    },
                    if is_enforcing {
                        SIGNAL_RED
                    } else {
                        BORDER_STRONG
                    },
                    if is_enforcing {
                        SIGNAL_RED
                    } else {
                        INK_PRIMARY
                    },
                    HitTarget::WelcomeToggleMode,
                );

                // Row 2: Background Service status.
                let r2_y = r1_y + 74;
                ops.push(DrawOp::Line {
                    x1: body_x,
                    y1: r2_y - 14,
                    x2: body_x + body_w,
                    y2: r2_y - 14,
                    color: BORDER_HAIR,
                });
                push_text(
                    ops,
                    body_x,
                    r2_y,
                    left_w,
                    22,
                    "Background service",
                    INK_PRIMARY,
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
                        "Connected to local background service."
                    } else {
                        "Running locally in this window."
                    },
                    INK_MUTED,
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
                        SIGNAL_OK_BG
                    } else {
                        BG_ELEVATED
                    }),
                    stroke: Some(if self.is_service_client() {
                        SIGNAL_OK
                    } else {
                        BORDER_HAIR
                    }),
                });
                push_text_centered(
                    ops,
                    act_x + 8,
                    r2_y + 4,
                    act_w - 16,
                    36,
                    if self.is_service_client() {
                        "Service active"
                    } else {
                        "Standalone"
                    },
                    if self.is_service_client() {
                        SIGNAL_OK
                    } else {
                        INK_SECONDARY
                    },
                    true,
                    FontTier::Small,
                );
            }
        }

        // Footer bar: quiet secondary action on left, 2-dot progress rail center, ONE primary action right.
        let foot_y = cy + card_h - 62;
        match self.welcome_stage {
            WelcomeStage::Intro => {
                draw_button(
                    ops,
                    hits,
                    body_x,
                    foot_y,
                    84,
                    38,
                    "Skip",
                    BG_SURFACE,
                    BORDER_HAIR,
                    INK_SECONDARY,
                    HitTarget::WelcomeSkip,
                );
                draw_button(
                    ops,
                    hits,
                    body_x + body_w - 132,
                    foot_y,
                    132,
                    38,
                    "Continue  >",
                    PRIMARY_BG,
                    PRIMARY_BG,
                    PRIMARY_INK,
                    HitTarget::WelcomeNext,
                );
            }
            WelcomeStage::Setup => {
                draw_button(
                    ops,
                    hits,
                    body_x,
                    foot_y,
                    92,
                    38,
                    "<  Back",
                    BG_SURFACE,
                    BORDER_HAIR,
                    INK_SECONDARY,
                    HitTarget::WelcomeBack,
                );
                draw_button(
                    ops,
                    hits,
                    body_x + body_w - 148,
                    foot_y,
                    148,
                    38,
                    "Open TaskGov  >",
                    PRIMARY_BG,
                    PRIMARY_BG,
                    PRIMARY_INK,
                    HitTarget::WelcomeFinish,
                );
            }
        }

        // Recordly-style minimalist 2-step page indicator dots.
        let dot_y = foot_y + 19;
        let dot_cx = cx + card_w / 2;
        let step0 = self.welcome_stage == WelcomeStage::Intro;
        ops.push(DrawOp::RoundRect {
            x: dot_cx - 16,
            y: dot_y - 3,
            w: if step0 { 16 } else { 6 },
            h: 6,
            radius: 3,
            fill: Some(if step0 { INK_PRIMARY } else { BORDER_STRONG }),
            stroke: None,
        });
        ops.push(DrawOp::RoundRect {
            x: dot_cx + (if step0 { 6 } else { -4 }),
            y: dot_y - 3,
            w: if step0 { 6 } else { 16 },
            h: 6,
            radius: 3,
            fill: Some(if step0 { BORDER_STRONG } else { INK_PRIMARY }),
            stroke: None,
        });
    }
}
