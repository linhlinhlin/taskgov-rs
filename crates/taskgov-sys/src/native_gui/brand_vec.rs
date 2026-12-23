//! Pure-Rust canonical Wiii Lab × TaskGov `Neko Peek` cubic Bézier sprite & Windows `HICON`
//! rasterizer (`#[forbid(unsafe_code)]`, 4×4 uniform SSAA).

#![forbid(unsafe_code)]

use super::aa::{blend_lut, dist_point_segment, BlendLut};
use super::Rgb;

/// Exact cubic Bézier segments of The Wiii Lab `Neko Peek` (`viewBox="0 0 256 256"`).
type CubicSeg = ((f32, f32), (f32, f32), (f32, f32), (f32, f32));

const NEKO_TAIL_BACK: &[CubicSeg] = &[
    ((28.0, 148.0), (20.0, 104.0), (43.0, 70.0), (82.0, 57.0)),
    ((82.0, 57.0), (120.0, 44.0), (173.0, 47.0), (207.0, 73.0)),
    ((207.0, 73.0), (235.0, 95.0), (244.0, 133.0), (232.0, 167.0)),
    (
        (232.0, 167.0),
        (218.0, 209.0),
        (179.0, 229.0),
        (127.0, 228.0),
    ),
    ((127.0, 228.0), (73.0, 227.0), (36.0, 198.0), (28.0, 148.0)),
];

const NEKO_HEAD: &[CubicSeg] = &[
    ((61.0, 133.0), (54.0, 111.0), (55.0, 80.0), (62.0, 56.0)),
    ((62.0, 56.0), (67.0, 38.0), (80.0, 31.0), (96.0, 41.0)),
    ((96.0, 41.0), (117.0, 30.0), (145.0, 27.0), (172.0, 33.0)),
    ((172.0, 33.0), (182.0, 15.0), (200.0, 15.0), (209.0, 34.0)),
    ((209.0, 34.0), (219.0, 55.0), (221.0, 86.0), (213.0, 112.0)),
    (
        (213.0, 112.0),
        (205.0, 138.0),
        (177.0, 154.0),
        (141.0, 155.0),
    ),
    ((141.0, 155.0), (105.0, 156.0), (71.0, 148.0), (61.0, 133.0)),
];

const NEKO_TAIL_FRONT: &[CubicSeg] = &[
    ((31.0, 136.0), (62.0, 159.0), (103.0, 174.0), (148.0, 177.0)),
    (
        (148.0, 177.0),
        (181.0, 179.0),
        (209.0, 170.0),
        (232.0, 148.0),
    ),
    (
        (232.0, 148.0),
        (235.0, 172.0),
        (225.0, 195.0),
        (203.0, 210.0),
    ),
    (
        (203.0, 210.0),
        (180.0, 226.0),
        (144.0, 232.0),
        (103.0, 226.0),
    ),
    ((103.0, 226.0), (60.0, 220.0), (32.0, 195.0), (26.0, 163.0)),
    ((26.0, 163.0), (24.0, 153.0), (26.0, 144.0), (31.0, 136.0)),
];

/// Cached straight-alpha `0xAA_RR_GG_BB` rasterization of the Wiii Lab × TaskGov emblem.
#[derive(Clone)]
pub(super) struct BrandSprite {
    pub(super) size: u32,
    pub(super) is_dark: bool,
    pub(super) armed: bool,
    pub(super) paused: bool,
    pub(super) load_step: u8,
    /// Straight-alpha `0xAA_RR_GG_BB` pixels for linear-light blending onto arbitrary surfaces.
    pub(super) rgba: Vec<u32>,
}

fn flatten_cubics(segs: &[CubicSeg], tx: f32, ty: f32, sc: f32) -> Vec<(f32, f32)> {
    const STEPS: usize = 16;
    let mut pts = Vec::with_capacity(segs.len() * STEPS);
    for &(p0, p1, p2, p3) in segs {
        for s in 0..STEPS {
            let t = s as f32 / STEPS as f32;
            let u = 1.0 - t;
            let x = u * u * u * p0.0
                + 3.0 * u * u * t * p1.0
                + 3.0 * u * t * t * p2.0
                + t * t * t * p3.0;
            let y = u * u * u * p0.1
                + 3.0 * u * u * t * p1.1
                + 3.0 * u * t * t * p2.1
                + t * t * t * p3.1;
            pts.push((tx + x * sc, ty + y * sc));
        }
    }
    pts
}

#[inline]
fn point_in_poly(px: f32, py: f32, poly: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let intersects =
            ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / ((yj - yi) + 1e-12) + xi);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[inline]
fn min_dist_poly_edge(px: f32, py: f32, poly: &[(f32, f32)]) -> f32 {
    let n = poly.len();
    let mut best = f32::INFINITY;
    for i in 0..n {
        let (x1, y1) = poly[i];
        let (x2, y2) = poly[(i + 1) % n];
        let d = dist_point_segment(px, py, x1, y1, x2, y2);
        if d < best {
            best = d;
        }
    }
    best
}

#[inline]
fn dist_arc(px: f32, py: f32, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) -> f32 {
    let vx = px - cx;
    let vy = py - cy;
    let ang = vy.atan2(vx);
    if ang >= a0 && ang <= a1 {
        (vx.hypot(vy) - r).abs()
    } else {
        let s0x = cx + r * a0.cos();
        let s0y = cy + r * a0.sin();
        let s1x = cx + r * a1.cos();
        let s1y = cy + r * a1.sin();
        (px - s0x).hypot(py - s0y).min((px - s1x).hypot(py - s1y))
    }
}

/// Composes a single source sample `(rgb, alpha)` over a linear-light RGBA accumulator.
#[inline]
fn over_lin(acc: &mut [f32; 4], rgb: Rgb, sa: f32, lut: &BlendLut) {
    if sa <= 0.001 {
        return;
    }
    let sr = lut.to_lin[rgb.0 as usize] as f32 / 4095.0;
    let sg = lut.to_lin[rgb.1 as usize] as f32 / 4095.0;
    let sb = lut.to_lin[rgb.2 as usize] as f32 / 4095.0;
    let inv = 1.0 - sa;
    acc[0] = sr * sa + acc[0] * inv;
    acc[1] = sg * sa + acc[1] * inv;
    acc[2] = sb * sa + acc[2] * inv;
    acc[3] = sa + acc[3] * inv;
}

/// Renders The Wiii Lab × TaskGov `Neko Peek` emblem into a straight-alpha `BrandSprite` using
/// 4×4 uniform supersampling (16× SSAA). When `with_tile` is true, mounts inside the canonical
/// obsidian rounded squircle (`taskgov-app-icon.svg`) for OS taskbar / titlebar icons.
///
/// Living telemetry states (`BRAND_SYSTEM.md §6`):
/// - `paused == true`: calm `Nap` pose (curved closed eyelids, beacon resting at `-62°`).
/// - `paused == false`: `Peek` pose with the Persimmon equilibrium beacon gliding continuously
///   along the calibrated orbital arc (`-68°` idle -> `-6°` saturation) via quantized `load_step`.
pub(super) fn render_taskgov_brand_sprite(
    size: u32,
    is_dark: bool,
    armed: bool,
    paused: bool,
    load_step: u8,
    with_tile: bool,
) -> BrandSprite {
    let sz = size.clamp(8, 256);
    let step = load_step.min(16);
    let scale_256 = sz as f32 / 256.0;
    let (ntx, nty, nsc, arc_cx, arc_cy, arc_r, node_r) = if with_tile {
        (26.0, 58.0, 0.68, 115.5, 147.5, 100.0, 14.0)
    } else {
        (10.0, 48.0, 0.76, 110.0, 148.0, 112.0, 14.5)
    };

    let tail_back_poly = flatten_cubics(NEKO_TAIL_BACK, ntx, nty, nsc);
    let head_poly = flatten_cubics(NEKO_HEAD, ntx, nty, nsc);
    let tail_front_poly = flatten_cubics(NEKO_TAIL_FRONT, ntx, nty, nsc);

    let eye_l = (ntx + 111.0 * nsc, nty + 103.0 * nsc, 10.0 * nsc, 15.0 * nsc);
    let eye_r = (ntx + 157.0 * nsc, nty + 100.0 * nsc, 10.0 * nsc, 15.0 * nsc);
    let nap_a0 = (26.0_f32).to_radians();
    let nap_a1 = (154.0_f32).to_radians();
    let nap_r = 12.0 * nsc;
    let nap_half_w = (3.4 * nsc).max(2.2);

    let a0 = (-76.0_f32).to_radians();
    let a1 = (2.0_f32).to_radians();
    let node_deg = if with_tile {
        -38.0_f32
    } else if paused {
        -62.0_f32
    } else {
        let t = step as f32 / 16.0;
        let base = -68.0 + t * 60.0;
        (base + if armed { 4.0 } else { 0.0 }).clamp(-68.0, -4.0)
    };
    let node_ang = node_deg.to_radians();
    let node_x = arc_cx + arc_r * node_ang.cos();
    let node_y = arc_cy + arc_r * node_ang.sin();
    let arc_half_w = if sz <= 24 { 7.0 } else { 5.2 };

    let use_dark_tail = is_dark || with_tile;
    let col_tail_back = if use_dark_tail {
        Rgb(102, 99, 99) // #666363
    } else {
        Rgb(42, 41, 40) // #2A2928
    };
    let col_tail_front = if use_dark_tail {
        Rgb(133, 128, 128) // #858080
    } else {
        Rgb(69, 66, 65) // #454241
    };
    let col_head = Rgb(245, 240, 230); // #F5F0E6 Milk
    let col_eye = Rgb(42, 41, 40); // #2A2928 Cocoa
    let col_arc = if use_dark_tail {
        Rgb(232, 91, 63) // #E85B3F Persimmon Lacquer (dark)
    } else {
        Rgb(214, 66, 39) // #D64227 Persimmon Lacquer (light)
    };
    let col_tile = Rgb(23, 24, 28); // #17181C Obsidian Slate
    let col_rim = Rgb(255, 255, 255);

    let lut = blend_lut();
    let mut rgba = vec![0u32; (sz as usize) * (sz as usize)];

    const OFF: [f32; 4] = [0.125, 0.375, 0.625, 0.875];
    let inv_scale = 1.0 / scale_256;

    let head_min_x = ntx + 50.0 * nsc;
    let head_max_x = ntx + 225.0 * nsc;
    let head_min_y = nty + 14.0 * nsc;
    let head_max_y = nty + 162.0 * nsc;

    for py in 0..sz {
        for px in 0..sz {
            let mut sum = [0.0f32; 4];
            for &oy in &OFF {
                let sy = (py as f32 + oy) * inv_scale;
                for &ox in &OFF {
                    let sx = (px as f32 + ox) * inv_scale;
                    let mut s = [0.0f32; 4];

                    if with_tile {
                        let qx = (sx - 128.0).abs() - 66.0;
                        let qy = (sy - 128.0).abs() - 66.0;
                        let td = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - 54.0;
                        if td <= 0.0 {
                            over_lin(&mut s, col_tile, 1.0, lut);
                            if td >= -3.5 {
                                over_lin(&mut s, col_rim, 0.11, lut);
                            }
                        }
                    }

                    if point_in_poly(sx, sy, &tail_back_poly) {
                        over_lin(&mut s, col_tail_back, 1.0, lut);
                    }
                    let in_head = point_in_poly(sx, sy, &head_poly);
                    if in_head {
                        over_lin(&mut s, col_head, 1.0, lut);
                    } else if !use_dark_tail
                        && sx >= head_min_x
                        && sx <= head_max_x
                        && sy >= head_min_y
                        && sy <= head_max_y
                        && min_dist_poly_edge(sx, sy, &head_poly) <= 2.2
                    {
                        over_lin(&mut s, col_eye, 0.18, lut);
                    }
                    if point_in_poly(sx, sy, &tail_front_poly) {
                        over_lin(&mut s, col_tail_front, 1.0, lut);
                    }
                    if paused {
                        let nl =
                            dist_arc(sx, sy, eye_l.0, eye_l.1 - 3.5 * nsc, nap_r, nap_a0, nap_a1);
                        let nr =
                            dist_arc(sx, sy, eye_r.0, eye_r.1 - 3.5 * nsc, nap_r, nap_a0, nap_a1);
                        if nl <= nap_half_w || nr <= nap_half_w {
                            over_lin(&mut s, col_eye, 1.0, lut);
                        }
                    } else {
                        let dl = ((sx - eye_l.0) / eye_l.2).hypot((sy - eye_l.1) / eye_l.3);
                        let dr = ((sx - eye_r.0) / eye_r.2).hypot((sy - eye_r.1) / eye_r.3);
                        if dl <= 1.0 || dr <= 1.0 {
                            over_lin(&mut s, col_eye, 1.0, lut);
                        }
                    }
                    if dist_arc(sx, sy, arc_cx, arc_cy, arc_r, a0, a1) <= arc_half_w
                        || (sx - node_x).hypot(sy - node_y) <= node_r
                    {
                        over_lin(&mut s, col_arc, 1.0, lut);
                    }

                    sum[0] += s[0];
                    sum[1] += s[1];
                    sum[2] += s[2];
                    sum[3] += s[3];
                }
            }
            let a = (sum[3] / 16.0).clamp(0.0, 1.0);
            if a <= 0.002 {
                continue;
            }
            let inv_a = 1.0 / a;
            let lr = ((sum[0] / 16.0) * inv_a).clamp(0.0, 1.0);
            let lg = ((sum[1] / 16.0) * inv_a).clamp(0.0, 1.0);
            let lb = ((sum[2] / 16.0) * inv_a).clamp(0.0, 1.0);
            let r = lut.to_srgb[(lr * 4095.0).round() as usize] as u32;
            let g = lut.to_srgb[(lg * 4095.0).round() as usize] as u32;
            let b = lut.to_srgb[(lb * 4095.0).round() as usize] as u32;
            let aa = (a * 255.0).round().clamp(0.0, 255.0) as u32;
            rgba[(py as usize) * (sz as usize) + (px as usize)] =
                (aa << 24) | (r << 16) | (g << 8) | b;
        }
    }

    BrandSprite {
        size: sz,
        is_dark,
        armed,
        paused,
        load_step: step,
        rgba,
    }
}

/// Renders a premultiplied-alpha `BGRA` Windows taskbar/titlebar icon bitmap (`size x size`)
/// matching canonical `taskgov-app-icon.svg` (node at `-38°`).
pub(super) fn render_taskgov_icon_premul_bgra(size: u32) -> Vec<u32> {
    let sp = render_taskgov_brand_sprite(size, true, false, false, 8, true);
    sp.rgba
        .into_iter()
        .map(|p| {
            let a = (p >> 24) & 0xFF;
            let r = (((p >> 16) & 0xFF) * a + 127) / 255;
            let g = (((p >> 8) & 0xFF) * a + 127) / 255;
            let b = ((p & 0xFF) * a + 127) / 255;
            (a << 24) | (r << 16) | (g << 8) | b
        })
        .collect()
}

/// Builds a WORD-aligned initialized 1-bpp monochrome AND-mask for `CreateIconIndirect`
/// (bit = `1` where pixel alpha is `0` / transparent, `0` where opaque/semi-transparent).
pub(super) fn build_icon_and_mask(bgra: &[u32], size: u32) -> Vec<u8> {
    let sz = size as usize;
    let stride = sz.div_ceil(16) * 2; // Win32 1-bpp CreateBitmap rows are WORD-aligned
    let mut mask = vec![0u8; stride * sz];
    for y in 0..sz {
        for x in 0..sz {
            let alpha = (bgra[y * sz + x] >> 24) & 0xFF;
            if alpha == 0 {
                mask[y * stride + (x / 8)] |= 0x80 >> (x % 8);
            }
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_sprite_renders_neko_ivory_and_persimmon_arc_cleanly() {
        let sp = render_taskgov_brand_sprite(48, true, true, false, 12, false);
        assert_eq!(sp.rgba.len(), 48 * 48);
        let has_ivory = sp.rgba.iter().any(|&p| {
            let (a, r, g, b) = (
                (p >> 24) & 0xFF,
                (p >> 16) & 0xFF,
                (p >> 8) & 0xFF,
                p & 0xFF,
            );
            a > 240 && r > 230 && g > 225 && b > 215
        });
        let has_persimmon = sp.rgba.iter().any(|&p| {
            let (a, r, g, b) = (
                (p >> 24) & 0xFF,
                (p >> 16) & 0xFF,
                (p >> 8) & 0xFF,
                p & 0xFF,
            );
            a > 200 && r > 200 && g < 120 && b < 90
        });
        assert!(has_ivory, "Neko Peek ivory head must be present");
        assert!(has_persimmon, "Persimmon governor arc must be present");

        // Verify live orbital load motion and paused Nap pose visibly change pixels.
        let sp_idle = render_taskgov_brand_sprite(48, true, false, false, 1, false);
        let sp_nap = render_taskgov_brand_sprite(48, true, false, true, 1, false);
        assert_ne!(sp.rgba, sp_idle.rgba, "orbital beacon must track live load");
        assert_ne!(
            sp_idle.rgba, sp_nap.rgba,
            "paused Nap pose must differ from Peek"
        );

        let ico32 = render_taskgov_icon_premul_bgra(32);
        assert_eq!(ico32.len(), 32 * 32);
        assert_eq!(
            ico32[0] >> 24,
            0,
            "Squircle icon corners must stay transparent"
        );
        let mask = build_icon_and_mask(&ico32, 32);
        assert_eq!(mask.len(), 4 * 32);
        assert_ne!(
            mask[0] & 0x80,
            0,
            "Top-left transparent corner bit must be 1"
        );
    }
}
