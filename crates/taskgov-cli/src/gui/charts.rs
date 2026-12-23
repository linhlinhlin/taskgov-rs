//! Canonical Wiii Lab × TaskGov emblem and anti-aliased telemetry charts (`#![forbid(unsafe_code)]`).
//!
//! Renders The Wiii Lab `Neko Peek` + Persimmon Lacquer governor equilibrium arc via cached 16×
//! supersampled cubic Bézier rasterization, and draws smooth anti-aliased Performance charts with
//! translucent area fills, live tip markers, and interactive cobalt hover crosshairs.

use taskgov_sys::{DrawOp, FontTier, Rgb};

use super::palette::ThemePalette;

/// Draws the canonical living Wiii Lab × TaskGov Neko Peek Bézier brand mark at `(x, y)` with size `sz`.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_brand_mark(
    ops: &mut Vec<DrawOp>,
    pal: &ThemePalette,
    x: i32,
    y: i32,
    sz: i32,
    armed: bool,
    load_norm: f32,
    paused: bool,
) {
    ops.push(DrawOp::BrandMark {
        x,
        y,
        size: sz,
        is_dark: pal.is_dark,
        armed,
        load_norm,
        paused,
    });
}

/// Draws an anti-aliased telemetry chart with subtle area fill, calibrated threshold hairline,
/// and interactive cobalt hover crosshair + live readout pill.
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
    unit_suffix: &str,
    cursor_pos: Option<(i32, i32)>,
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
            pal.border_subtle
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
    let max_pts = 32usize;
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

    let pts_i: Vec<(i32, i32)> = sampled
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

    let stroke_col = if is_alert {
        pal.signal_red
    } else {
        pal.ink_primary
    };

    if pts_i.len() >= 2 {
        // Subtle vertical translucent tint grounding the live telemetry curve.
        ops.push(DrawOp::AreaFill {
            points: pts_i.clone(),
            baseline_y: plot_y + plot_h,
            color: if is_alert {
                pal.signal_red
            } else {
                pal.ink_secondary
            },
            top_alpha: if pal.is_dark { 34 } else { 24 },
        });
        let pts_f: Vec<(f32, f32)> = pts_i
            .iter()
            .map(|&(px, py)| (px as f32 + 0.5, py as f32 + 0.5))
            .collect();
        ops.push(DrawOp::PolylineAa {
            points: pts_f,
            color: stroke_col,
            width: 1.75,
        });
    }

    // Crisp anti-aliased sample nodes + live tip focus ring.
    let step = if pts_i.len() > 16 { 2 } else { 1 };
    let last_idx = pts_i.len().saturating_sub(1);
    for (idx, &(px, py)) in pts_i.iter().enumerate() {
        if idx % step != 0 && idx != last_idx {
            continue;
        }
        let val = sampled[idx];
        let hot = alert_threshold.map(|t| val >= t).unwrap_or(false);
        let col = if hot { pal.signal_red } else { pal.ink_primary };
        if idx == last_idx {
            ops.push(DrawOp::CircleAa {
                cx: px as f32 + 0.5,
                cy: py as f32 + 0.5,
                r: 4.5,
                fill: Some(pal.bg_surface),
                stroke: Some(col),
                stroke_w: 1.6,
            });
            ops.push(DrawOp::CircleAa {
                cx: px as f32 + 0.5,
                cy: py as f32 + 0.5,
                r: 2.0,
                fill: Some(col),
                stroke: None,
                stroke_w: 1.0,
            });
        } else {
            ops.push(DrawOp::CircleAa {
                cx: px as f32 + 0.5,
                cy: py as f32 + 0.5,
                r: 1.65,
                fill: Some(col),
                stroke: None,
                stroke_w: 1.0,
            });
        }
    }

    // Interactive hover crosshair + live readout badge when pointer hovers over the plot.
    if let Some((mx, my)) = cursor_pos {
        if mx >= plot_x && mx <= plot_x + plot_w && my >= plot_y && my <= plot_y + plot_h {
            let mut best_i = 0usize;
            let mut best_dx = i32::MAX;
            for (idx, &(px, _)) in pts_i.iter().enumerate() {
                let dx = (px - mx).abs();
                if dx < best_dx {
                    best_dx = dx;
                    best_i = idx;
                }
            }
            let (hx, hy) = pts_i[best_i];
            let hv = sampled[best_i];
            ops.push(DrawOp::Line {
                x1: hx,
                y1: plot_y,
                x2: hx,
                y2: plot_y + plot_h,
                color: pal.accent_focus,
            });
            ops.push(DrawOp::CircleAa {
                cx: hx as f32 + 0.5,
                cy: hy as f32 + 0.5,
                r: 4.0,
                fill: Some(pal.bg_surface),
                stroke: Some(pal.accent_focus),
                stroke_w: 1.8,
            });
            let lbl = if unit_suffix == "%" {
                format!("{hv:.1}%")
            } else {
                crate::format::fmt_rate((hv.max(0.0) * 1024.0).round() as u64)
            };
            let pill_w = ((lbl.len() as i32) * 8 + 16).clamp(64, (plot_w - 16).max(64));
            let pill_x = if hx + 8 + pill_w <= plot_x + plot_w {
                hx + 8
            } else {
                (hx - 8 - pill_w).max(plot_x)
            };
            let pill_y = (hy - 12).clamp(plot_y, plot_y + plot_h - 22);
            ops.push(DrawOp::RoundRect {
                x: pill_x,
                y: pill_y,
                w: pill_w,
                h: 20,
                radius: 5,
                fill: Some(pal.bg_elevated),
                stroke: Some(pal.accent_focus),
            });
            ops.push(DrawOp::Text {
                x: pill_x,
                y: pill_y + 1,
                w: pill_w,
                h: 18,
                text: lbl,
                color: pal.ink_primary,
                bold: true,
                mono: true,
                size: FontTier::Small,
                align_right: false,
                align_center: true,
            });
        }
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
    ops.push(DrawOp::FillRect {
        x: budget_x - 1,
        y,
        w: 2,
        h: 16,
        color: pal.ink_secondary,
    });
}

/// Draws a compact anti-aliased live CPU sparkline inside the Process Inspector drawer.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_mini_sparkline(
    ops: &mut Vec<DrawOp>,
    pal: &ThemePalette,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    values: &[f64],
    alert_threshold: f64,
) {
    ops.push(DrawOp::RoundRect {
        x,
        y,
        w,
        h,
        radius: 6,
        fill: Some(pal.bg_canvas),
        stroke: Some(pal.border_subtle),
    });
    if values.is_empty() {
        return;
    }
    let max_v = values.iter().copied().fold(15.0f64, f64::max).min(100.0);
    let last_v = values.last().copied().unwrap_or(0.0);
    let hot = last_v >= alert_threshold;
    let stroke_col = if hot {
        pal.signal_red
    } else {
        pal.accent_focus
    };
    let px0 = x + 6;
    let pw = (w - 12).max(16);
    let py0 = y + 5;
    let ph = (h - 10).max(12);
    let n = values.len();
    let pts_i: Vec<(i32, i32)> = values
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let fx = if n <= 1 {
                1.0
            } else {
                i as f64 / (n - 1) as f64
            };
            let fy = (v / max_v).clamp(0.0, 1.0);
            let px = px0 + (fx * pw as f64).round() as i32;
            let py = py0 + ph - (fy * ph as f64).round() as i32;
            (px, py)
        })
        .collect();
    if pts_i.len() >= 2 {
        ops.push(DrawOp::AreaFill {
            points: pts_i.clone(),
            baseline_y: py0 + ph,
            color: stroke_col,
            top_alpha: if pal.is_dark { 42 } else { 28 },
        });
        let pts_f: Vec<(f32, f32)> = pts_i
            .iter()
            .map(|&(px, py)| (px as f32 + 0.5, py as f32 + 0.5))
            .collect();
        ops.push(DrawOp::PolylineAa {
            points: pts_f,
            color: stroke_col,
            width: 1.5,
        });
    }
    if let Some(&(lx, ly)) = pts_i.last() {
        ops.push(DrawOp::CircleAa {
            cx: lx as f32 + 0.5,
            cy: ly as f32 + 0.5,
            r: 2.6,
            fill: Some(stroke_col),
            stroke: None,
            stroke_w: 1.0,
        });
    }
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
        w: w.max(1),
        h: h.max(1),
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
        w: w.max(1),
        h: h.max(1),
        text: text.to_string(),
        color,
        bold,
        mono: false,
        size,
        align_right: false,
        align_center: true,
    });
}
