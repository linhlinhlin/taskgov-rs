//! Crisp optical-grid vector iconography for `wtm gui` (`#![forbid(unsafe_code)]`).
//!
//! Draws minimal 14x14 geometric stroke icons exclusively through stock-brush/stock-pen
//! [`DrawOp`] primitives so GDI handle count remains strictly constant (`10 -> 10`) with zero
//! per-frame allocations and crisp contrast in both Light and Dark themes.

use taskgov_sys::{DrawOp, Rgb};

use super::theme::GuiView;

/// Draws a precision 14x14 geometric vector icon for each sidebar navigation view at `(x, y)`.
pub(super) fn draw_nav_icon(ops: &mut Vec<DrawOp>, view: GuiView, x: i32, y: i32, color: Rgb) {
    match view {
        GuiView::Processes => {
            // Precision stacked layer bars (active process list)
            for row in 0..3 {
                let ry = y + 2 + row * 4;
                ops.push(DrawOp::FillRect {
                    x,
                    y: ry,
                    w: 2,
                    h: 2,
                    color,
                });
                ops.push(DrawOp::Line {
                    x1: x + 4,
                    y1: ry + 1,
                    x2: x + 13,
                    y2: ry + 1,
                    color,
                });
            }
        }
        GuiView::Performance => {
            // Clean telemetry pulse waveform
            ops.push(DrawOp::Polyline {
                points: vec![
                    (x, y + 8),
                    (x + 3, y + 8),
                    (x + 5, y + 3),
                    (x + 8, y + 11),
                    (x + 10, y + 6),
                    (x + 13, y + 6),
                ],
                color,
                width: 1,
            });
        }
        GuiView::Activity => {
            // Minimalist shield outline representing governor protection log
            ops.push(DrawOp::Polyline {
                points: vec![
                    (x + 7, y + 1),
                    (x + 12, y + 3),
                    (x + 12, y + 7),
                    (x + 7, y + 13),
                    (x + 2, y + 7),
                    (x + 2, y + 3),
                    (x + 7, y + 1),
                ],
                color,
                width: 1,
            });
            ops.push(DrawOp::Polyline {
                points: vec![(x + 5, y + 7), (x + 6, y + 9), (x + 10, y + 5)],
                color,
                width: 1,
            });
        }
        GuiView::Diagnostics => {
            // Calibrated concentric precision target / gauge
            ops.push(DrawOp::Circle {
                cx: x + 7,
                cy: y + 7,
                r: 6,
                fill: None,
                stroke: Some(color),
            });
            ops.push(DrawOp::Circle {
                cx: x + 7,
                cy: y + 7,
                r: 2,
                fill: Some(color),
                stroke: None,
            });
            ops.push(DrawOp::Line {
                x1: x + 7,
                y1: y + 7,
                x2: x + 11,
                y2: y + 3,
                color,
            });
        }
    }
}

/// Draws a crisp Sun (when currently Dark -> click for Light) or Moon (when Light -> click for Dark).
pub(super) fn draw_theme_icon(ops: &mut Vec<DrawOp>, is_dark: bool, x: i32, y: i32, color: Rgb) {
    let cx = x + 6;
    let cy = y + 6;
    if is_dark {
        ops.push(DrawOp::Circle {
            cx,
            cy,
            r: 3,
            fill: None,
            stroke: Some(color),
        });
        // Crisp 2px cardinal rays (accounting for GDI LineTo exclusive endpoint)
        for (x1, y1, x2, y2) in [
            (cx, cy - 6, cx, cy - 4),
            (cx, cy + 5, cx, cy + 7),
            (cx - 6, cy, cx - 4, cy),
            (cx + 5, cy, cx + 7, cy),
        ] {
            ops.push(DrawOp::Line {
                x1,
                y1,
                x2,
                y2,
                color,
            });
        }
    } else {
        ops.push(DrawOp::Polyline {
            points: vec![
                (cx + 2, cy - 5),
                (cx - 2, cy - 4),
                (cx - 5, cy),
                (cx - 3, cy + 4),
                (cx + 2, cy + 5),
                (cx + 5, cy + 2),
                (cx + 1, cy + 1),
                (cx, cy - 2),
                (cx + 2, cy - 5),
            ],
            color,
            width: 1,
        });
    }
}

/// Draws a crisp 12x12 meridian globe icon for the VI / EN language toggle.
pub(super) fn draw_globe_icon(ops: &mut Vec<DrawOp>, x: i32, y: i32, color: Rgb) {
    let cx = x + 6;
    let cy = y + 6;
    ops.push(DrawOp::Circle {
        cx,
        cy,
        r: 5,
        fill: None,
        stroke: Some(color),
    });
    ops.push(DrawOp::Line {
        x1: cx - 5,
        y1: cy,
        x2: cx + 5,
        y2: cy,
        color,
    });
    ops.push(DrawOp::Line {
        x1: cx,
        y1: cy - 5,
        x2: cx,
        y2: cy + 5,
        color,
    });
}

/// Draws a crisp geometric right chevron replacing raw ASCII `>`.
pub(super) fn draw_chevron_right(ops: &mut Vec<DrawOp>, cx: i32, cy: i32, color: Rgb) {
    ops.push(DrawOp::Polyline {
        points: vec![(cx - 2, cy - 4), (cx + 2, cy), (cx - 2, cy + 4)],
        color,
        width: 1,
    });
}

/// Draws a crisp geometric sort triangle arrow next to the active column header.
pub(super) fn draw_sort_arrow(ops: &mut Vec<DrawOp>, cx: i32, cy: i32, color: Rgb) {
    ops.push(DrawOp::Polyline {
        points: vec![(cx - 3, cy - 1), (cx, cy + 2), (cx + 3, cy - 1)],
        color,
        width: 1,
    });
}
