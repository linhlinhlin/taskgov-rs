//! Pure-Rust (`#![forbid(unsafe_code)]`) 5×7 LED dot-matrix typography and bespoke dot-matrix
//! telemetry visualizations (`Equalizer`, `Concentric Ring`, `ECG Waveform`, `Peak Trace`,
//! `Dual-Rail Network Trace`, and `Conformal Budget Ruler`) for `wtm gui`.

use core::f64::consts::{PI, TAU};

use taskgov_sys::{DrawOp, Rgb};

use super::theme::{
    BORDER_STRONG, DOT_DIM, DOT_MID, DOT_OFF, DOT_ON, SIGNAL_RED, SIGNAL_RED_PEAK, SIGNAL_RED_SOFT,
};

/// 5-column × 7-row crisp LED bitmap rows (MSB = leftmost column, bit 4..0).
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x0E, 0x11, 0x01, 0x06, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        'A' | 'a' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' | 'b' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' | 'c' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' | 'd' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' | 'e' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' | 'f' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' | 'g' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'K' | 'k' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'M' | 'm' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' | 'n' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' | 'o' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'R' | 'r' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' | 's' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' | 't' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'V' | 'v' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        _ => [0x00; 7],
    }
}

/// Computes rendered pixel width of `text` in the 5×7 dot-matrix font.
pub(super) fn dot_text_width(text: &str, pitch: i32) -> i32 {
    let mut w = 0i32;
    for (i, ch) in text.chars().enumerate() {
        if i > 0 {
            w += pitch;
        }
        let cols = if ch == '.' || ch == ':' {
            2
        } else if ch == ' ' {
            3
        } else {
            5
        };
        w += cols * pitch;
    }
    w.saturating_sub(pitch.saturating_sub(2))
}

/// Renders crisp dot-matrix LED characters starting at `(x, y)`.
pub(super) fn draw_dot_text(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    text: &str,
    pitch: i32,
    radius: i32,
    color: Rgb,
) {
    let mut cx = x;
    for ch in text.chars() {
        if ch == ' ' {
            cx += 3 * pitch;
            continue;
        }
        if ch == '.' {
            ops.push(DrawOp::Circle {
                cx: cx + radius,
                cy: y + 6 * pitch,
                r: radius,
                fill: Some(color),
                stroke: None,
            });
            cx += 2 * pitch + pitch;
            continue;
        }
        let rows = glyph_5x7(ch);
        for (row_idx, &bits) in rows.iter().enumerate() {
            for col in 0..5 {
                if (bits & (1 << (4 - col))) != 0 {
                    ops.push(DrawOp::Circle {
                        cx: cx + col * pitch,
                        cy: y + (row_idx as i32) * pitch,
                        r: radius,
                        fill: Some(color),
                        stroke: None,
                    });
                }
            }
        }
        cx += 6 * pitch;
    }
}

/// Resamples `values` into `buckets` normalized `[0.0, 1.0]` values using max-preserving bins
/// so short spikes remain visible rather than averaged away.
fn resample_bins(values: &[f64], max_val: f64, buckets: usize) -> Vec<f64> {
    if buckets == 0 {
        return Vec::new();
    }
    let denom = max_val.max(1e-6);
    if values.is_empty() {
        return vec![0.0; buckets];
    }
    let mut out = vec![0.0; buckets];
    let n = values.len();
    if n <= buckets {
        let offset = buckets - n;
        for (i, &v) in values.iter().enumerate() {
            out[offset + i] = (v / denom).clamp(0.0, 1.0);
        }
    } else {
        for (b, slot) in out.iter_mut().enumerate() {
            let start = (b * n) / buckets;
            let end = (((b + 1) * n) / buckets).max(start + 1).min(n);
            let peak = values[start..end].iter().copied().fold(0.0f64, f64::max);
            *slot = (peak / denom).clamp(0.0, 1.0);
        }
    }
    out
}

/// Card 01 (`CPU LOAD`): Vertical LED dot-matrix equalizer columns.
/// Nominal active LEDs glow crisp off-white; high-load rows (`>= 75%`) and the newest hot column
/// illuminate in focal vermilion.
pub(super) fn draw_dot_equalizer(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    values: &[f64],
    max_val: f64,
) {
    let pitch_x = 9;
    let pitch_y = 9;
    let cols = ((w - 4) / pitch_x).clamp(8, 28) as usize;
    let rows = ((h - 4) / pitch_y).clamp(5, 11) as usize;
    let grid_w = (cols as i32 - 1) * pitch_x;
    let grid_h = (rows as i32 - 1) * pitch_y;
    let x0 = x + (w - grid_w) / 2;
    let y_bot = y + h - (h - grid_h) / 2;
    let bins = resample_bins(values, max_val, cols);

    for (c, &frac) in bins.iter().enumerate() {
        let lit = (frac * rows as f64).ceil() as usize;
        let is_hot_col = frac >= 0.78 || (c + 1 == cols && frac >= 0.65);
        for r in 0..rows {
            let cx = x0 + (c as i32) * pitch_x;
            let cy = y_bot - (r as i32) * pitch_y;
            let color = if r < lit {
                let row_frac = (r + 1) as f64 / rows as f64;
                if row_frac >= 0.78 || (is_hot_col && r + 1 == lit) {
                    SIGNAL_RED
                } else if r + 1 == lit {
                    DOT_ON
                } else {
                    DOT_MID
                }
            } else {
                DOT_OFF
            };
            ops.push(DrawOp::Circle {
                cx,
                cy,
                r: 2,
                fill: Some(color),
                stroke: None,
            });
        }
    }
}

/// Card 02 (`MEMORY`): Concentric dual-ring radial dot-matrix gauge with centered dot numeral.
pub(super) fn draw_dot_ring_gauge(
    ops: &mut Vec<DrawOp>,
    cx: i32,
    cy: i32,
    radius: i32,
    percent: u32,
    center_label: &str,
) {
    let outer_dots = 36usize;
    let inner_dots = 24usize;
    let frac = (percent.min(100) as f64) / 100.0;
    let active_outer = (frac * outer_dots as f64).round() as usize;
    let active_inner = (frac * inner_dots as f64).round() as usize;
    let start_angle = -PI / 2.0;

    for i in 0..outer_dots {
        let ang = start_angle + (i as f64 / outer_dots as f64) * TAU;
        let px = cx + (ang.cos() * radius as f64).round() as i32;
        let py = cy + (ang.sin() * radius as f64).round() as i32;
        let seg_frac = (i + 1) as f64 / outer_dots as f64;
        let color = if i < active_outer {
            if seg_frac > 0.80 || (percent >= 80 && i + 2 >= active_outer) {
                SIGNAL_RED
            } else {
                DOT_ON
            }
        } else {
            DOT_OFF
        };
        ops.push(DrawOp::Circle {
            cx: px,
            cy: py,
            r: 2,
            fill: Some(color),
            stroke: None,
        });
    }

    let inner_r = (radius - 9).max(16);
    for i in 0..inner_dots {
        let ang = start_angle + (i as f64 / inner_dots as f64) * TAU;
        let px = cx + (ang.cos() * inner_r as f64).round() as i32;
        let py = cy + (ang.sin() * inner_r as f64).round() as i32;
        let color = if i < active_inner {
            if percent >= 82 && i + 1 >= active_inner {
                SIGNAL_RED_SOFT
            } else {
                DOT_DIM
            }
        } else {
            DOT_OFF
        };
        ops.push(DrawOp::Circle {
            cx: px,
            cy: py,
            r: 1,
            fill: Some(color),
            stroke: None,
        });
    }

    let pitch = 3;
    let tw = dot_text_width(center_label, pitch);
    let th = 6 * pitch;
    draw_dot_text(
        ops,
        cx - tw / 2,
        cy - th / 2,
        center_label,
        pitch,
        1,
        if percent >= 85 { SIGNAL_RED } else { DOT_ON },
    );
}

/// Card 03 (`GPU ENGINE`): Dot-matrix ECG / telemetry waveform with horizontal dotted baseline,
/// quiet background matrix grid, and vermilion peak impulse vertical ticks.
pub(super) fn draw_dot_ecg_waveform(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    values: &[f64],
    enabled: bool,
) {
    let pitch_x = 6;
    let cols = ((w - 4) / pitch_x).clamp(14, 42) as usize;
    let x0 = x + (w - (cols as i32 - 1) * pitch_x) / 2;
    let base_y = y + h - 12;
    let mid_y = y + h / 2;
    let span_y = (h - 22).max(16) as f64;

    // Quiet reference matrix rails (base + mid dotted line, DeerFlow 06 Medical Monitor cadence).
    for c in 0..cols {
        let px = x0 + (c as i32) * pitch_x;
        ops.push(DrawOp::Circle {
            cx: px,
            cy: base_y,
            r: 1,
            fill: Some(DOT_OFF),
            stroke: None,
        });
        if c % 2 == 0 {
            ops.push(DrawOp::Circle {
                cx: px,
                cy: mid_y,
                r: 1,
                fill: Some(DOT_OFF),
                stroke: None,
            });
        }
    }
    if !enabled {
        return;
    }

    let bins = resample_bins(values, 100.0, cols);
    let peak_idx = bins
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(i, _)| i)
        .unwrap_or(0);
    let peak_val = bins.get(peak_idx).copied().unwrap_or(0.0);

    let mut prev_y: Option<i32> = None;
    for (c, &frac) in bins.iter().enumerate() {
        let px = x0 + (c as i32) * pitch_x;
        let py = base_y - (frac * span_y).round() as i32;
        let is_peak = frac >= 0.50 || (peak_val > 0.02 && c == peak_idx);

        // Bridge steep vertical jumps with discrete LED dots for true ECG pulse cadence.
        if let Some(py0) = prev_y {
            let (lo, hi) = if py < py0 { (py, py0) } else { (py0, py) };
            let mut sy = lo + 4;
            while sy < hi - 2 {
                ops.push(DrawOp::Circle {
                    cx: px,
                    cy: sy,
                    r: 1,
                    fill: Some(if is_peak { SIGNAL_RED_SOFT } else { DOT_DIM }),
                    stroke: None,
                });
                sy += 4;
            }
        }
        ops.push(DrawOp::Circle {
            cx: px,
            cy: py,
            r: if is_peak { 2 } else { 1 },
            fill: Some(if is_peak { SIGNAL_RED } else { DOT_ON }),
            stroke: None,
        });
        prev_y = Some(py);
    }
}

/// Card 04 (`DISK I/O`): Dotted trace curve with a concentric vermilion target ring around the peak.
pub(super) fn draw_dot_peak_trace(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    values: &[f64],
    max_val: f64,
) {
    let pitch_x = 7;
    let cols = ((w - 8) / pitch_x).clamp(12, 36) as usize;
    let x0 = x + (w - (cols as i32 - 1) * pitch_x) / 2;
    let y_bot = y + h - 12;
    let span_y = (h - 24).max(16) as f64;

    // Reference baseline dots.
    for c in 0..cols {
        ops.push(DrawOp::Circle {
            cx: x0 + (c as i32) * pitch_x,
            cy: y_bot,
            r: 1,
            fill: Some(DOT_OFF),
            stroke: None,
        });
    }

    let bins = resample_bins(values, max_val, cols);
    let mut peak_idx = cols.saturating_sub(1);
    let mut peak_val = -1.0f64;
    for (i, &v) in bins.iter().enumerate() {
        if v >= peak_val {
            peak_val = v;
            peak_idx = i;
        }
    }

    let mut pts = Vec::with_capacity(cols);
    for (i, &frac) in bins.iter().enumerate() {
        let px = x0 + (i as i32) * pitch_x;
        let py = y_bot - (frac * span_y).round() as i32;
        pts.push((px, py));
        ops.push(DrawOp::Circle {
            cx: px,
            cy: py,
            r: if i == peak_idx && peak_val > 0.01 {
                2
            } else {
                1
            },
            fill: Some(if i == peak_idx && peak_val > 0.01 {
                SIGNAL_RED_PEAK
            } else {
                DOT_ON
            }),
            stroke: None,
        });
    }

    // Fill subtle interpolated midpoint dots so the dotted curve reads continuously like DeerFlow 09.
    for pair in pts.windows(2) {
        let mx = (pair[0].0 + pair[1].0) / 2;
        let my = (pair[0].1 + pair[1].1) / 2;
        ops.push(DrawOp::Circle {
            cx: mx,
            cy: my,
            r: 1,
            fill: Some(DOT_MID),
            stroke: None,
        });
    }

    if let Some(&(px, py)) = pts.get(peak_idx) {
        if peak_val > 0.01 {
            ops.push(DrawOp::Circle {
                cx: px,
                cy: py,
                r: 6,
                fill: None,
                stroke: Some(SIGNAL_RED),
            });
        }
    }
}

/// Card 05 (`NETWORK`): Dual-rail dot-matrix RX (white) & TX (dimmed steel) activity trace
/// with a vermilion live signal dot at the latest point.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_dot_dual_trace(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    rx_values: &[f64],
    tx_values: &[f64],
    max_val: f64,
) {
    let pitch_x = 7;
    let cols = ((w - 8) / pitch_x).clamp(10, 36) as usize;
    let x0 = x + (w - (cols as i32 - 1) * pitch_x) / 2;
    let mid_y = y + h / 2;
    let half_span = ((h - 18) / 2).max(10) as f64;

    for c in 0..cols {
        ops.push(DrawOp::Circle {
            cx: x0 + (c as i32) * pitch_x,
            cy: mid_y,
            r: 1,
            fill: Some(DOT_OFF),
            stroke: None,
        });
    }

    let rx_bins = resample_bins(rx_values, max_val, cols);
    let tx_bins = resample_bins(tx_values, max_val, cols);
    for c in 0..cols {
        let px = x0 + (c as i32) * pitch_x;
        let rx_y = mid_y - (rx_bins[c] * half_span).round() as i32;
        let tx_y = mid_y + (tx_bins[c] * half_span).round() as i32;
        let is_latest = c + 1 == cols;
        ops.push(DrawOp::Circle {
            cx: px,
            cy: rx_y,
            r: if is_latest { 2 } else { 1 },
            fill: Some(if is_latest { SIGNAL_RED } else { DOT_ON }),
            stroke: None,
        });
        ops.push(DrawOp::Circle {
            cx: px,
            cy: tx_y,
            r: 1,
            fill: Some(DOT_MID),
            stroke: None,
        });
    }
}

/// Card 06 (`CONFORMAL GATE`): Proportional dot-matrix latency budget ruler (`0 .. 2*budget_ms`).
/// Dots stay crisp white within budget and shift strictly to vermilion beyond the budget line.
pub(super) fn draw_conformal_ruler(
    ops: &mut Vec<DrawOp>,
    x: i32,
    y: i32,
    w: i32,
    q_hat_ms: f64,
    budget_ms: f64,
) {
    let pitch = 8;
    let dots = ((w - 8) / pitch).clamp(16, 44) as usize;
    let scale_max = (budget_ms * 2.0).max(2.0);
    let budget_idx = ((budget_ms / scale_max) * dots as f64).round() as usize;
    let fill_idx = ((q_hat_ms / scale_max).clamp(0.0, 1.0) * dots as f64).ceil() as usize;

    for i in 0..dots {
        let cx = x + 4 + (i as i32) * pitch;
        let over_budget = i >= budget_idx;
        let color = if i < fill_idx {
            if over_budget {
                SIGNAL_RED
            } else {
                DOT_ON
            }
        } else {
            DOT_OFF
        };
        ops.push(DrawOp::Circle {
            cx,
            cy: y + 6,
            r: 2,
            fill: Some(color),
            stroke: None,
        });
    }

    // Crisp budget threshold tick right through the dot ruler.
    let bx = x + 4 + (budget_idx.min(dots.saturating_sub(1)) as i32) * pitch;
    ops.push(DrawOp::Line {
        x1: bx,
        y1: y - 2,
        x2: bx,
        y2: y + 14,
        color: BORDER_STRONG,
    });
}
