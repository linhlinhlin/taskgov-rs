//! Subpixel anti-aliased optical-grid vector iconography for `wtm gui` (`#![forbid(unsafe_code)]`).
//!
//! Draws minimal 14×14 geometric icons at calibrated `1.35 px` optical stroke weight via
//! analytical SDF primitives (`CircleAa`, `PolylineAa`) so icons remain razor-sharp at every
//! Per-Monitor DPI scale (100%–200%) with zero per-frame GDI handle allocations.

use taskgov_sys::{DrawOp, Rgb};

use super::theme::GuiView;

/// Draws a precision 14×14 subpixel anti-aliased vector icon for each sidebar navigation view.
pub(super) fn draw_nav_icon(ops: &mut Vec<DrawOp>, view: GuiView, x: i32, y: i32, color: Rgb) {
    let fx = x as f32;
    let fy = y as f32;
    match view {
        GuiView::Processes => {
            // Precision stacked layer bars with crisp circular nodes
            for row in 0..3 {
                let ry = fy + 2.5 + (row as f32) * 4.5;
                ops.push(DrawOp::CircleAa {
                    cx: fx + 1.5,
                    cy: ry,
                    r: 1.15,
                    fill: Some(color),
                    stroke: None,
                    stroke_w: 1.0,
                });
                ops.push(DrawOp::PolylineAa {
                    points: vec![(fx + 4.5, ry), (fx + 13.0, ry)],
                    color,
                    width: 1.35,
                });
            }
        }
        GuiView::Performance => {
            // Smooth calibrated telemetry pulse waveform
            ops.push(DrawOp::PolylineAa {
                points: vec![
                    (fx + 0.5, fy + 8.0),
                    (fx + 3.2, fy + 8.0),
                    (fx + 5.4, fy + 2.5),
                    (fx + 8.4, fy + 11.5),
                    (fx + 10.6, fy + 6.0),
                    (fx + 13.5, fy + 6.0),
                ],
                color,
                width: 1.4,
            });
        }
        GuiView::Analytics => {
            // Clean 3-bar ascending statistical column chart
            for (bx, top_y) in [
                (fx + 2.2, fy + 7.5),
                (fx + 7.0, fy + 4.5),
                (fx + 11.8, fy + 2.0),
            ] {
                ops.push(DrawOp::PolylineAa {
                    points: vec![(bx, top_y), (bx, fy + 12.2)],
                    color,
                    width: 2.0,
                });
            }
            ops.push(DrawOp::PolylineAa {
                points: vec![(fx + 0.8, fy + 12.5), (fx + 13.2, fy + 12.5)],
                color,
                width: 1.2,
            });
        }
        GuiView::WaitChains => {
            // Interlocking thread wait-chain link nodes (top-left -> center -> bottom-right)
            ops.push(DrawOp::CircleAa {
                cx: fx + 3.0,
                cy: fy + 3.2,
                r: 2.0,
                fill: None,
                stroke: Some(color),
                stroke_w: 1.35,
            });
            ops.push(DrawOp::CircleAa {
                cx: fx + 11.0,
                cy: fy + 7.0,
                r: 2.0,
                fill: None,
                stroke: Some(color),
                stroke_w: 1.35,
            });
            ops.push(DrawOp::CircleAa {
                cx: fx + 3.0,
                cy: fy + 10.8,
                r: 2.0,
                fill: None,
                stroke: Some(color),
                stroke_w: 1.35,
            });
            ops.push(DrawOp::PolylineAa {
                points: vec![(fx + 4.9, fy + 4.0), (fx + 9.0, fy + 6.1)],
                color,
                width: 1.3,
            });
            ops.push(DrawOp::PolylineAa {
                points: vec![(fx + 9.0, fy + 7.9), (fx + 4.9, fy + 10.0)],
                color,
                width: 1.3,
            });
        }
        GuiView::Startup => {
            // Clean upward launch arrow emerging from a baseline
            ops.push(DrawOp::PolylineAa {
                points: vec![(fx + 7.0, fy + 10.5), (fx + 7.0, fy + 2.2)],
                color,
                width: 1.4,
            });
            ops.push(DrawOp::PolylineAa {
                points: vec![
                    (fx + 3.6, fy + 5.6),
                    (fx + 7.0, fy + 2.0),
                    (fx + 10.4, fy + 5.6),
                ],
                color,
                width: 1.4,
            });
            ops.push(DrawOp::PolylineAa {
                points: vec![(fx + 2.5, fy + 12.4), (fx + 11.5, fy + 12.4)],
                color,
                width: 1.35,
            });
        }
        GuiView::Services => {
            // Precision system service ring with cardinal teeth
            ops.push(DrawOp::CircleAa {
                cx: fx + 7.0,
                cy: fy + 7.0,
                r: 3.4,
                fill: None,
                stroke: Some(color),
                stroke_w: 1.35,
            });
            ops.push(DrawOp::CircleAa {
                cx: fx + 7.0,
                cy: fy + 7.0,
                r: 1.1,
                fill: Some(color),
                stroke: None,
                stroke_w: 1.0,
            });
            for (x1, y1, x2, y2) in [
                (7.0, 1.4, 7.0, 3.2),
                (7.0, 10.8, 7.0, 12.6),
                (1.4, 7.0, 3.2, 7.0),
                (10.8, 7.0, 12.6, 7.0),
            ] {
                ops.push(DrawOp::PolylineAa {
                    points: vec![(fx + x1, fy + y1), (fx + x2, fy + y2)],
                    color,
                    width: 1.35,
                });
            }
        }
        GuiView::Activity => {
            // Minimalist architectural shield + interior verification check
            ops.push(DrawOp::PolylineAa {
                points: vec![
                    (fx + 7.0, fy + 1.0),
                    (fx + 12.2, fy + 3.1),
                    (fx + 12.2, fy + 7.2),
                    (fx + 7.0, fy + 13.0),
                    (fx + 1.8, fy + 7.2),
                    (fx + 1.8, fy + 3.1),
                    (fx + 7.0, fy + 1.0),
                ],
                color,
                width: 1.35,
            });
            ops.push(DrawOp::PolylineAa {
                points: vec![
                    (fx + 4.6, fy + 7.2),
                    (fx + 6.3, fy + 9.0),
                    (fx + 9.6, fy + 5.2),
                ],
                color,
                width: 1.35,
            });
        }
        GuiView::Ports => {
            // Two calibrated linked network endpoint nodes
            ops.push(DrawOp::CircleAa {
                cx: fx + 3.4,
                cy: fy + 4.0,
                r: 2.3,
                fill: None,
                stroke: Some(color),
                stroke_w: 1.35,
            });
            ops.push(DrawOp::CircleAa {
                cx: fx + 10.6,
                cy: fy + 10.0,
                r: 2.3,
                fill: None,
                stroke: Some(color),
                stroke_w: 1.35,
            });
            ops.push(DrawOp::PolylineAa {
                points: vec![(fx + 5.2, fy + 5.5), (fx + 8.8, fy + 8.5)],
                color,
                width: 1.35,
            });
            ops.push(DrawOp::CircleAa {
                cx: fx + 11.2,
                cy: fy + 3.4,
                r: 1.1,
                fill: Some(color),
                stroke: None,
                stroke_w: 1.0,
            });
        }
        GuiView::Diagnostics => {
            // Calibrated concentric precision telemetry gauge
            ops.push(DrawOp::CircleAa {
                cx: fx + 7.0,
                cy: fy + 7.0,
                r: 5.7,
                fill: None,
                stroke: Some(color),
                stroke_w: 1.35,
            });
            ops.push(DrawOp::CircleAa {
                cx: fx + 7.0,
                cy: fy + 7.0,
                r: 1.6,
                fill: Some(color),
                stroke: None,
                stroke_w: 1.0,
            });
            ops.push(DrawOp::PolylineAa {
                points: vec![(fx + 7.0, fy + 7.0), (fx + 10.6, fy + 3.4)],
                color,
                width: 1.35,
            });
        }
    }
}

/// Draws a smooth anti-aliased Sun (when currently Dark) or Crescent Moon (when currently Light).
pub(super) fn draw_theme_icon(ops: &mut Vec<DrawOp>, is_dark: bool, x: i32, y: i32, color: Rgb) {
    let cx = x as f32 + 6.0;
    let cy = y as f32 + 6.0;
    if is_dark {
        ops.push(DrawOp::CircleAa {
            cx,
            cy,
            r: 2.6,
            fill: None,
            stroke: Some(color),
            stroke_w: 1.3,
        });
        // 8 crisp radial optical rays (cardinal + 45° diagonal)
        for step in 0..8 {
            let ang = (step as f32) * std::f32::consts::FRAC_PI_4;
            let (s, c) = ang.sin_cos();
            ops.push(DrawOp::PolylineAa {
                points: vec![(cx + c * 4.4, cy + s * 4.4), (cx + c * 5.9, cy + s * 5.9)],
                color,
                width: 1.25,
            });
        }
    } else {
        // Sleek geometric crescent moon
        ops.push(DrawOp::PolylineAa {
            points: vec![
                (cx + 2.2, cy - 5.0),
                (cx - 1.2, cy - 4.4),
                (cx - 4.0, cy - 2.0),
                (cx - 4.8, cy + 0.8),
                (cx - 3.6, cy + 3.6),
                (cx - 0.8, cy + 5.1),
                (cx + 2.6, cy + 4.7),
                (cx + 4.9, cy + 2.3),
                (cx + 2.0, cy + 2.4),
                (cx - 0.4, cy + 1.0),
                (cx - 0.9, cy - 1.7),
                (cx + 0.4, cy - 4.0),
                (cx + 2.2, cy - 5.0),
            ],
            color,
            width: 1.3,
        });
    }
}

/// Draws a crisp anti-aliased 12×12 meridian globe icon for the VI / EN language toggle.
pub(super) fn draw_globe_icon(ops: &mut Vec<DrawOp>, x: i32, y: i32, color: Rgb) {
    let cx = x as f32 + 6.0;
    let cy = y as f32 + 6.0;
    ops.push(DrawOp::CircleAa {
        cx,
        cy,
        r: 5.2,
        fill: None,
        stroke: Some(color),
        stroke_w: 1.25,
    });
    ops.push(DrawOp::PolylineAa {
        points: vec![(cx - 5.0, cy), (cx + 5.0, cy)],
        color,
        width: 1.15,
    });
    // Left & right meridian arcs for authentic globe geometry
    ops.push(DrawOp::PolylineAa {
        points: vec![
            (cx, cy - 5.1),
            (cx - 2.0, cy - 2.6),
            (cx - 2.4, cy),
            (cx - 2.0, cy + 2.6),
            (cx, cy + 5.1),
            (cx + 2.0, cy + 2.6),
            (cx + 2.4, cy),
            (cx + 2.0, cy - 2.6),
            (cx, cy - 5.1),
        ],
        color,
        width: 1.1,
    });
}

/// Draws a crisp anti-aliased geometric right chevron replacing raw ASCII `>`.
pub(super) fn draw_chevron_right(ops: &mut Vec<DrawOp>, cx: i32, cy: i32, color: Rgb) {
    let fx = cx as f32;
    let fy = cy as f32;
    ops.push(DrawOp::PolylineAa {
        points: vec![(fx - 2.0, fy - 3.8), (fx + 2.0, fy), (fx - 2.0, fy + 3.8)],
        color,
        width: 1.35,
    });
}

/// Draws a crisp anti-aliased geometric down chevron for expanded app groups.
pub(super) fn draw_chevron_down(ops: &mut Vec<DrawOp>, cx: i32, cy: i32, color: Rgb) {
    let fx = cx as f32;
    let fy = cy as f32;
    ops.push(DrawOp::PolylineAa {
        points: vec![(fx - 3.8, fy - 1.8), (fx, fy + 2.2), (fx + 3.8, fy - 1.8)],
        color,
        width: 1.35,
    });
}

/// Draws a crisp anti-aliased sort indicator caret next to the active column header.
pub(super) fn draw_sort_arrow(ops: &mut Vec<DrawOp>, cx: i32, cy: i32, color: Rgb) {
    let fx = cx as f32;
    let fy = cy as f32;
    ops.push(DrawOp::PolylineAa {
        points: vec![(fx - 3.2, fy - 1.2), (fx, fy + 2.2), (fx + 3.2, fy - 1.2)],
        color,
        width: 1.35,
    });
}

/// Draws a crisp 12×12 anti-aliased magnifying glass inside the live process filter bar.
pub(super) fn draw_search_icon(ops: &mut Vec<DrawOp>, x: i32, y: i32, color: Rgb) {
    let fx = x as f32;
    let fy = y as f32;
    ops.push(DrawOp::CircleAa {
        cx: fx + 4.8,
        cy: fy + 4.8,
        r: 3.7,
        fill: None,
        stroke: Some(color),
        stroke_w: 1.35,
    });
    ops.push(DrawOp::PolylineAa {
        points: vec![(fx + 7.6, fy + 7.6), (fx + 11.0, fy + 11.0)],
        color,
        width: 1.4,
    });
}

/// Draws a crisp 14×14 Linear/Radix panel-left sidebar collapse toggle icon.
pub(super) fn draw_sidebar_toggle_icon(ops: &mut Vec<DrawOp>, x: i32, y: i32, color: Rgb) {
    ops.push(DrawOp::RoundRect {
        x,
        y: y + 1,
        w: 14,
        h: 12,
        radius: 3,
        fill: None,
        stroke: Some(color),
    });
    ops.push(DrawOp::Line {
        x1: x + 5,
        y1: y + 2,
        x2: x + 5,
        y2: y + 12,
        color,
    });
}

/// Draws a minimal 12×12 anti-aliased help-circle icon (`?`) for the sidebar utility row.
pub(super) fn draw_help_icon(ops: &mut Vec<DrawOp>, x: i32, y: i32, color: Rgb) {
    let cx = x as f32 + 6.0;
    let cy = y as f32 + 6.0;
    ops.push(DrawOp::CircleAa {
        cx,
        cy,
        r: 5.2,
        fill: None,
        stroke: Some(color),
        stroke_w: 1.25,
    });
    ops.push(DrawOp::PolylineAa {
        points: vec![
            (cx - 1.5, cy - 1.6),
            (cx - 0.8, cy - 2.6),
            (cx + 0.8, cy - 2.6),
            (cx + 1.5, cy - 1.5),
            (cx, cy - 0.1),
            (cx, cy + 1.1),
        ],
        color,
        width: 1.2,
    });
    ops.push(DrawOp::CircleAa {
        cx,
        cy: cy + 3.0,
        r: 0.85,
        fill: Some(color),
        stroke: None,
        stroke_w: 1.0,
    });
}

/// Draws a clean 12×12 anti-aliased 4-point pulse star for the Governor Pulse sidebar card.
pub(super) fn draw_pulse_star_icon(ops: &mut Vec<DrawOp>, x: i32, y: i32, color: Rgb) {
    let cx = x as f32 + 6.0;
    let cy = y as f32 + 6.0;
    ops.push(DrawOp::PolylineAa {
        points: vec![
            (cx, cy - 5.0),
            (cx + 1.4, cy - 1.4),
            (cx + 5.0, cy),
            (cx + 1.4, cy + 1.4),
            (cx, cy + 5.0),
            (cx - 1.4, cy + 1.4),
            (cx - 5.0, cy),
            (cx - 1.4, cy - 1.4),
            (cx, cy - 5.0),
        ],
        color,
        width: 1.15,
    });
}
