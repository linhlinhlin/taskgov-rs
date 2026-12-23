//! Geometric TaskGov emblem and straight-line + square-mark telemetry charts (`#![forbid(unsafe_code)]`).
//!
//! Draws charts using straight segments and square sample marks (always rendering isolated points)
//! with quiet baselines, direct values, and OKLCH palette adaptation across Light & Dark themes.

use taskgov_sys::{DrawOp, FontTier, Rgb};

use super::palette::ThemePalette;

/// Draws the minimal 2x2 TaskGov geometric brand emblem at `(x, y)` with size `sz`.
pub(super) fn draw_brand_mark(ops: &mut Vec<DrawOp>, pal: &ThemePalette, x: i32, y: i32, sz: i32) {
    let gap = (sz / 6).max(2);
    let cell = ((sz - gap) / 2).max(4);
    let r = (cell / 4).max(2);
    // Top-left, bottom-left, bottom-right in calibrated neutral ink; top-right active node in persimmon.
    ops.push(DrawOp::RoundRect {
        x,
        y,
        w: cell,
        h: cell,
        radius: r,
        fill: Some(pal.ink_primary),
        stroke: None,
    });
    ops.push(DrawOp::RoundRect {
        x: x + cell + gap,
        y,
        w: cell,
        h: cell,
        radius: r,
        fill: Some(pal.signal_red),
        stroke: None,
    });
    ops.push(DrawOp::RoundRect {
        x,
        y: y + cell + gap,
        w: cell,
        h: cell,
        radius: r,
        fill: Some(pal.ink_secondary),
        stroke: None,
    });
    ops.push(DrawOp::RoundRect {
        x: x + cell + gap,
        y: y + cell + gap,
        w: cell,
        h: cell,
        radius: r,
        fill: Some(pal.border_strong),
        stroke: None,
    });
}

/// Draws a clean straight-line + square-mark telemetry chart (always rendering isolated points).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_line_chart(
    ops: &mut Vec<DrawOp>,
    pal: &ThemePalette,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    title: &str,
    current_label: &str,
    sub_label: &str,
    values: &[f64],
    max_val: f64,
    alert_threshold: Option<f64>,
) {
    let is_alert = alert_threshold
        .and_then(|t| values.last().map(|&v| v >= t))
        .unwrap_or(false);

    ops.push(DrawOp::RoundRect {
        x,
        y,
        w,
        h,
        radius: 10,
        fill: Some(pal.bg_surface),
        stroke: Some(if is_alert {
            pal.signal_red
        } else {
            pal.border_hair
        }),
    });

    push_text(
        ops,
        x + 18,
        y + 14,
        170,
        20,
        title,
        pal.ink_secondary,
        false,
        false,
        FontTier::Body,
        false,
    );
    push_text(
        ops,
        x + w - 184,
        y + 12,
        166,
        24,
        current_label,
        if is_alert {
            pal.signal_red
        } else {
            pal.ink_primary
        },
        true,
        true,
        FontTier::Title,
        true,
    );
    if !sub_label.is_empty() {
        push_text(
            ops,
            x + 18,
            y + 36,
            w - 36,
            18,
            sub_label,
            pal.ink_muted,
            false,
            false,
            FontTier::Small,
            false,
        );
    }

    let plot_x = x + 18;
    let plot_y = y + 62;
    let plot_w = (w - 36).max(40);
    let plot_h = (h - 82).max(36);

    ops.push(DrawOp::Line {
        x1: plot_x,
        y1: plot_y + plot_h,
        x2: plot_x + plot_w,
        y2: plot_y + plot_h,
        color: pal.border_hair,
    });
    if let Some(th) = alert_threshold {
        let frac = (th / max_val.max(1e-6)).clamp(0.0, 1.0);
        let ty = plot_y + plot_h - (frac * plot_h as f64).round() as i32;
        ops.push(DrawOp::Line {
            x1: plot_x,
            y1: ty,
            x2: plot_x + plot_w,
            y2: ty,
            color: pal.border_strong,
        });
    }

    let n = values.len();
    if n == 0 {
        return;
    }

    let denom = max_val.max(1e-6);
    let max_pts = 28usize;
    let sampled: Vec<f64> = if n <= max_pts {
        values.to_vec()
    } else {
        (0..max_pts)
            .map(|b| {
                let s = (b * n) / max_pts;
                let e = (((b + 1) * n) / max_pts).max(s + 1).min(n);
                values[s..e].iter().copied().fold(0.0f64, f64::max)
            })
            .collect()
    };

    let pts: Vec<(i32, i32)> = sampled
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let fx = if sampled.len() == 1 {
                1.0
            } else {
                i as f64 / (sampled.len() - 1) as f64
            };
            let fy = (v / denom).clamp(0.0, 1.0);
            let px = plot_x + (fx * (plot_w - 6) as f64).round() as i32 + 3;
            let py = plot_y + plot_h - 3 - (fy * (plot_h - 6) as f64).round() as i32;
            (px, py)
        })
        .collect();

    if pts.len() >= 2 {
        ops.push(DrawOp::Polyline {
            points: pts.clone(),
            color: if is_alert {
                pal.signal_red
            } else {
                pal.ink_primary
            },
            width: 2,
        });
    }

    // Crisp square marks on sampled points (always rendering isolated points cleanly).
    let step = if pts.len() > 14 { 2 } else { 1 };
    let last_idx = pts.len().saturating_sub(1);
    for (idx, &(px, py)) in pts.iter().enumerate() {
        if idx % step != 0 && idx != last_idx {
            continue;
        }
        let val = sampled[idx];
        let hot = alert_threshold.map(|t| val >= t).unwrap_or(false);
        let sq = if idx == last_idx { 6 } else { 4 };
        ops.push(DrawOp::FillRect {
            x: px - sq / 2,
            y: py - sq / 2,
            w: sq,
            h: sq,
            color: if hot { pal.signal_red } else { pal.ink_primary },
        });
    }
}

/// Draws a clean horizontal proportional ruler with a single threshold tick (for Diagnostics).
pub(super) fn draw_budget_ruler(
    ops: &mut Vec<DrawOp>,
    pal: &ThemePalette,
    x: i32,
    y: i32,
    w: i32,
    value_ms: f64,
    budget_ms: f64,
) {
    let scale_max = (budget_ms * 2.0).max(2.0);
    let fill_w = ((value_ms / scale_max).clamp(0.0, 1.0) * w as f64).round() as i32;
    let budget_x = x + ((budget_ms / scale_max).clamp(0.0, 1.0) * w as f64).round() as i32;
    let over = value_ms > budget_ms;

    ops.push(DrawOp::RoundRect {
        x,
        y: y + 4,
        w,
        h: 8,
        radius: 4,
        fill: Some(pal.border_hair),
        stroke: None,
    });
    if fill_w > 0 {
        ops.push(DrawOp::RoundRect {
            x,
            y: y + 4,
            w: fill_w.max(6).min(w),
            h: 8,
            radius: 4,
            fill: Some(if over {
                pal.signal_red
            } else {
                pal.ink_primary
            }),
            stroke: None,
        });
    }
    ops.push(DrawOp::Line {
        x1: budget_x,
        y1: y,
        x2: budget_x,
        y2: y + 16,
        color: pal.border_strong,
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn push_text(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    text: &str,
    color: Rgb,
    bold: bool,
    mono: bool,
    size: FontTier,
    align_right: bool,
) {
    ops.push(DrawOp::Text {
        x,
        y,
        w,
        h,
        text: text.to_string(),
        color,
        bold,
        mono,
        size,
        align_right,
        align_center: false,
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn push_text_centered(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    text: &str,
    color: Rgb,
    bold: bool,
    size: FontTier,
) {
    ops.push(DrawOp::Text {
        x,
        y,
        w,
        h,
        text: text.to_string(),
        color,
        bold,
        mono: false,
        size,
        align_right: false,
        align_center: true,
    });
}
