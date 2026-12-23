//! Pure-Rust gamma-correct analytical SDF and cubic Bézier anti-aliased software rasterizer
//! (`#[forbid(unsafe_code)]`).
//!
//! Renders crisp subpixel rounded rectangles, circles, arcs, polylines, chart area fills, and
//! The Wiii Lab × TaskGov Neko Peek Bézier brand emblem (4×4 uniform SSAA) directly into a
//! 32-bit `BGRA` `CreateDIBSection` surface with zero external crates, zero `gdiplus.dll`
//! overhead, and strictly zero per-frame GDI handle allocations.

#![forbid(unsafe_code)]

use std::sync::OnceLock;

use super::brand_vec::BrandSprite;
use super::Rgb;

/// Cached IEC 61966-2-1 sRGB <-> linear light lookup tables (12-bit linear precision).
pub(super) struct BlendLut {
    pub(super) to_lin: [u16; 256],
    pub(super) to_srgb: [u8; 4096],
}

pub(super) fn blend_lut() -> &'static BlendLut {
    static LUT: OnceLock<BlendLut> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut to_lin = [0u16; 256];
        for (i, slot) in to_lin.iter_mut().enumerate() {
            let s = i as f64 / 255.0;
            let lin = if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            };
            *slot = (lin * 4095.0).round().clamp(0.0, 4095.0) as u16;
        }
        let mut to_srgb = [0u8; 4096];
        for (i, slot) in to_srgb.iter_mut().enumerate() {
            let l = i as f64 / 4095.0;
            let s = if l <= 0.0031308 {
                l * 12.92
            } else {
                1.055 * l.powf(1.0 / 2.4) - 0.055
            };
            *slot = (s * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        BlendLut { to_lin, to_srgb }
    })
}

#[inline]
pub(super) const fn pack_opaque_bgra(c: Rgb) -> u32 {
    0xFF00_0000 | ((c.0 as u32) << 16) | ((c.1 as u32) << 8) | (c.2 as u32)
}

#[inline]
fn blend_pixel_linear(dst: u32, src: Rgb, cov: f32, lut: &BlendLut) -> u32 {
    if cov <= 0.002 {
        return dst;
    }
    if cov >= 0.998 {
        return pack_opaque_bgra(src);
    }
    let a = (cov * 4096.0 + 0.5) as u32;
    let inv = 4096u32.saturating_sub(a);
    let dr = ((dst >> 16) & 0xFF) as usize;
    let dg = ((dst >> 8) & 0xFF) as usize;
    let db = (dst & 0xFF) as usize;

    let lr = (lut.to_lin[dr] as u32 * inv + lut.to_lin[src.0 as usize] as u32 * a + 2048) >> 12;
    let lg = (lut.to_lin[dg] as u32 * inv + lut.to_lin[src.1 as usize] as u32 * a + 2048) >> 12;
    let lb = (lut.to_lin[db] as u32 * inv + lut.to_lin[src.2 as usize] as u32 * a + 2048) >> 12;

    let r = lut.to_srgb[lr.min(4095) as usize] as u32;
    let g = lut.to_srgb[lg.min(4095) as usize] as u32;
    let b = lut.to_srgb[lb.min(4095) as usize] as u32;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

/// Top-down 32-bit `BGRA` (`0xAA_RR_GG_BB`) software canvas view backed by a persistent DIB.
pub(super) struct Surface<'a> {
    pub(super) pixels: &'a mut [u32],
    pub(super) width: i32,
    pub(super) height: i32,
}

impl<'a> Surface<'a> {
    pub(super) fn new(pixels: &'a mut [u32], width: i32, height: i32) -> Self {
        Self {
            pixels,
            width: width.max(0),
            height: height.max(0),
        }
    }

    #[inline]
    fn blend_at(&mut self, x: i32, y: i32, rgb: Rgb, cov: f32, lut: &BlendLut) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        let idx = (y as usize) * (self.width as usize) + (x as usize);
        if let Some(slot) = self.pixels.get_mut(idx) {
            *slot = blend_pixel_linear(*slot, rgb, cov, lut);
        }
    }

    /// Fast clipped solid rectangle fill (LLVM auto-vectorizes row fills).
    pub(super) fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb) {
        if w <= 0 || h <= 0 || self.width <= 0 || self.height <= 0 {
            return;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = x.saturating_add(w).min(self.width);
        let y1 = y.saturating_add(h).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let px = pack_opaque_bgra(color);
        let stride = self.width as usize;
        for row in y0..y1 {
            let start = (row as usize) * stride + (x0 as usize);
            let end = (row as usize) * stride + (x1 as usize);
            if end <= self.pixels.len() {
                self.pixels[start..end].fill(px);
            }
        }
    }

    /// Gamma-correct translucent rectangle fill (e.g. modal backdrop scrim).
    pub(super) fn fill_rect_alpha(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        color: Rgb,
        alpha: u8,
    ) {
        if w <= 0 || h <= 0 || alpha == 0 || self.width <= 0 || self.height <= 0 {
            return;
        }
        if alpha == 255 {
            self.fill_rect(x, y, w, h, color);
            return;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = x.saturating_add(w).min(self.width);
        let y1 = y.saturating_add(h).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let lut = blend_lut();
        let cov = alpha as f32 / 255.0;
        let stride = self.width as usize;
        for row in y0..y1 {
            let start = (row as usize) * stride + (x0 as usize);
            let end = (row as usize) * stride + (x1 as usize);
            if let Some(slice) = self.pixels.get_mut(start..end) {
                for px in slice {
                    *px = blend_pixel_linear(*px, color, cov, lut);
                }
            }
        }
    }

    /// Crisp 1px rectangular border.
    pub(super) fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb) {
        if w <= 0 || h <= 0 {
            return;
        }
        self.fill_rect(x, y, w, 1, color);
        if h > 1 {
            self.fill_rect(x, y.saturating_add(h).saturating_sub(1), w, 1, color);
        }
        if h > 2 {
            self.fill_rect(x, y.saturating_add(1), 1, h - 2, color);
            if w > 1 {
                self.fill_rect(
                    x.saturating_add(w).saturating_sub(1),
                    y.saturating_add(1),
                    1,
                    h - 2,
                    color,
                );
            }
        }
    }

    /// Analytical SDF anti-aliased rounded rectangle with fast interior scanline bypass and
    /// single-pass outer-edge compositing (zero double-blend on `fill` + `stroke`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn aa_round_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        fill: Option<Rgb>,
        stroke: Option<Rgb>,
        stroke_w: f32,
    ) {
        // Avoid redundant double-blending when stroke matches fill.
        let eff_stroke = if stroke == fill { None } else { stroke };
        if w <= 0.0 || h <= 0.0 || (fill.is_none() && eff_stroke.is_none()) {
            return;
        }
        let r = radius.clamp(0.0, (w * 0.5).min(h * 0.5));
        let sw = stroke_w.max(0.75);
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let bx = (w * 0.5 - r).max(0.0);
        let by = (h * 0.5 - r).max(0.0);

        let min_x = (x.floor() as i32).saturating_sub(1).max(0);
        let max_x = ((x + w).ceil() as i32)
            .saturating_add(1)
            .min(self.width.saturating_sub(1));
        let min_y = (y.floor() as i32).saturating_sub(1).max(0);
        let max_y = ((y + h).ceil() as i32)
            .saturating_add(1)
            .min(self.height.saturating_sub(1));
        if min_x > max_x || min_y > max_y {
            return;
        }

        let inset = (r.ceil() as i32).max(sw.ceil() as i32).saturating_add(2);
        let sw_pad = (sw.ceil() as i32).saturating_add(2);
        let fast_x0 = (x.ceil() as i32).saturating_add(inset).max(min_x);
        let fast_x1 = ((x + w).floor() as i32).saturating_sub(inset).min(max_x);
        let fast_y0 = (y.ceil() as i32).saturating_add(sw_pad).max(min_y);
        let fast_y1 = ((y + h).floor() as i32).saturating_sub(sw_pad).min(max_y);
        let has_fast_strip = fast_x0 < fast_x1 && fast_y0 <= fast_y1;
        let fill_packed = fill.map(pack_opaque_bgra);
        let lut = blend_lut();
        let stride = self.width as usize;

        for py in min_y..=max_y {
            let fy = (py as f32 + 0.5 - cy).abs();
            let qy = fy - by;
            let row_off = (py as usize) * stride;
            let row_fast = has_fast_strip && py >= fast_y0 && py <= fast_y1;

            let mut px = min_x;
            while px <= max_x {
                if row_fast && px == fast_x0 {
                    if let Some(fp) = fill_packed {
                        let end = row_off + (fast_x1 as usize) + 1;
                        if end <= self.pixels.len() {
                            self.pixels[row_off + (fast_x0 as usize)..end].fill(fp);
                        }
                    }
                    px = fast_x1 + 1;
                    continue;
                }
                let fx = (px as f32 + 0.5 - cx).abs();
                let qx = fx - bx;
                let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;

                let idx = row_off + (px as usize);
                if let Some(slot) = self.pixels.get_mut(idx) {
                    match (fill, eff_stroke) {
                        (Some(fc), Some(sc)) => {
                            let outer_cov = (0.5 - d).clamp(0.0, 1.0);
                            if outer_cov > 0.002 {
                                // Smoothly transition interior color from `sc` (outer band `[-sw, 0]`)
                                // to `fc` (`d < -sw`), then blend once against `*slot` with `outer_cov`.
                                let inner_t = (0.5 - (d + sw)).clamp(0.0, 1.0);
                                let mixed = if inner_t <= 0.002 {
                                    sc
                                } else if inner_t >= 0.998 {
                                    fc
                                } else {
                                    let t12 = (inner_t * 4096.0 + 0.5) as u32;
                                    let inv = 4096u32.saturating_sub(t12);
                                    let lr = (lut.to_lin[sc.0 as usize] as u32 * inv
                                        + lut.to_lin[fc.0 as usize] as u32 * t12
                                        + 2048)
                                        >> 12;
                                    let lg = (lut.to_lin[sc.1 as usize] as u32 * inv
                                        + lut.to_lin[fc.1 as usize] as u32 * t12
                                        + 2048)
                                        >> 12;
                                    let lb = (lut.to_lin[sc.2 as usize] as u32 * inv
                                        + lut.to_lin[fc.2 as usize] as u32 * t12
                                        + 2048)
                                        >> 12;
                                    Rgb(
                                        lut.to_srgb[lr.min(4095) as usize],
                                        lut.to_srgb[lg.min(4095) as usize],
                                        lut.to_srgb[lb.min(4095) as usize],
                                    )
                                };
                                *slot = blend_pixel_linear(*slot, mixed, outer_cov, lut);
                            }
                        }
                        (Some(fc), None) => {
                            let cov = (0.5 - d).clamp(0.0, 1.0);
                            if cov > 0.002 {
                                *slot = blend_pixel_linear(*slot, fc, cov, lut);
                            }
                        }
                        (None, Some(sc)) => {
                            let dist_ring = (d + sw * 0.5).abs() - sw * 0.5;
                            let cov = (0.5 - dist_ring).clamp(0.0, 1.0);
                            if cov > 0.002 {
                                *slot = blend_pixel_linear(*slot, sc, cov, lut);
                            }
                        }
                        (None, None) => {}
                    }
                }
                px += 1;
            }
        }
    }

    /// Analytical SDF anti-aliased circle / ring.
    pub(super) fn aa_circle(
        &mut self,
        cx: f32,
        cy: f32,
        r: f32,
        fill: Option<Rgb>,
        stroke: Option<Rgb>,
        stroke_w: f32,
    ) {
        if r <= 0.0 || (fill.is_none() && stroke.is_none()) {
            return;
        }
        let sw = stroke_w.max(0.75);
        let pad = r + sw * 0.5 + 1.5;
        let min_x = (cx - pad).floor().max(0.0) as i32;
        let max_x = ((cx + pad).ceil() as i32).min(self.width - 1);
        let min_y = (cy - pad).floor().max(0.0) as i32;
        let max_y = ((cy + pad).ceil() as i32).min(self.height - 1);
        let lut = blend_lut();

        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - cy;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - cx;
                let d = dx.hypot(dy) - r;
                if let Some(fc) = fill {
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.002 {
                        self.blend_at(px, py, fc, cov, lut);
                    }
                }
                if let Some(sc) = stroke {
                    let cov = (0.5 + sw * 0.5 - d.abs()).clamp(0.0, 1.0);
                    if cov > 0.002 {
                        self.blend_at(px, py, sc, cov, lut);
                    }
                }
            }
        }
    }

    /// Analytical SDF anti-aliased line segment with rounded endpoints.
    pub(super) fn aa_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Rgb) {
        let half = (width.max(0.75)) * 0.5;
        let pad = half + 1.5;
        let min_x = (x1.min(x2) - pad).floor().max(0.0) as i32;
        let max_x = ((x1.max(x2) + pad).ceil() as i32).min(self.width - 1);
        let min_y = (y1.min(y2) - pad).floor().max(0.0) as i32;
        let max_y = ((y1.max(y2) + pad).ceil() as i32).min(self.height - 1);
        let lut = blend_lut();

        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let d = dist_point_segment(fx, fy, x1, y1, x2, y2);
                let cov = (0.5 + half - d).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_at(px, py, color, cov, lut);
                }
            }
        }
    }

    /// Joint-seamless analytical SDF anti-aliased polyline.
    pub(super) fn aa_polyline(&mut self, points: &[(f32, f32)], width: f32, color: Rgb) {
        if points.len() < 2 {
            return;
        }
        let half = (width.max(0.75)) * 0.5;
        let pad = half + 1.5;
        let lut = blend_lut();

        if points.len() <= 24 {
            // Evaluate exact `min_dist` over all segments inside the tight bounding box so
            // vector icons have mathematically seamless joints with zero double-blend blobs.
            let (mut x0, mut x1) = (f32::INFINITY, f32::NEG_INFINITY);
            let (mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY);
            for &(px, py) in points {
                x0 = x0.min(px);
                x1 = x1.max(px);
                y0 = y0.min(py);
                y1 = y1.max(py);
            }
            let min_x = (x0 - pad).floor().max(0.0) as i32;
            let max_x = ((x1 + pad).ceil() as i32).min(self.width - 1);
            let min_y = (y0 - pad).floor().max(0.0) as i32;
            let max_y = ((y1 + pad).ceil() as i32).min(self.height - 1);
            for py in min_y..=max_y {
                let fy = py as f32 + 0.5;
                for px in min_x..=max_x {
                    let fx = px as f32 + 0.5;
                    let mut best = f32::INFINITY;
                    for seg in points.windows(2) {
                        let d = dist_point_segment(fx, fy, seg[0].0, seg[0].1, seg[1].0, seg[1].1);
                        if d < best {
                            best = d;
                        }
                    }
                    let cov = (0.5 + half - best).clamp(0.0, 1.0);
                    if cov > 0.002 {
                        self.blend_at(px, py, color, cov, lut);
                    }
                }
            }
            return;
        }

        // Long telemetry charts: monotonic-x column sweep checking only overlapping segments.
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        for &(px, _) in points {
            min_x = min_x.min(px);
            max_x = max_x.max(px);
        }
        let ix0 = (min_x - pad).floor().max(0.0) as i32;
        let ix1 = ((max_x + pad).ceil() as i32).min(self.width - 1);
        for px in ix0..=ix1 {
            let fx = px as f32 + 0.5;
            let mut y_lo = f32::INFINITY;
            let mut y_hi = f32::NEG_INFINITY;
            let mut any = false;
            for seg in points.windows(2) {
                let sx0 = seg[0].0.min(seg[1].0) - pad;
                let sx1 = seg[0].0.max(seg[1].0) + pad;
                if fx >= sx0 && fx <= sx1 {
                    y_lo = y_lo.min(seg[0].1.min(seg[1].1));
                    y_hi = y_hi.max(seg[0].1.max(seg[1].1));
                    any = true;
                }
            }
            if !any {
                continue;
            }
            let iy0 = (y_lo - pad).floor().max(0.0) as i32;
            let iy1 = ((y_hi + pad).ceil() as i32).min(self.height - 1);
            for py in iy0..=iy1 {
                let fy = py as f32 + 0.5;
                let mut best = f32::INFINITY;
                for seg in points.windows(2) {
                    let sx0 = seg[0].0.min(seg[1].0) - pad;
                    let sx1 = seg[0].0.max(seg[1].0) + pad;
                    if fx >= sx0 && fx <= sx1 {
                        let d = dist_point_segment(fx, fy, seg[0].0, seg[0].1, seg[1].0, seg[1].1);
                        if d < best {
                            best = d;
                        }
                    }
                }
                let cov = (0.5 + half - best).clamp(0.0, 1.0);
                if cov > 0.002 {
                    self.blend_at(px, py, color, cov, lut);
                }
            }
        }
    }

    /// Translucent vertical fade area fill beneath a monotonic telemetry chart curve.
    pub(super) fn aa_area_fill(
        &mut self,
        points: &[(f32, f32)],
        baseline_y: f32,
        color: Rgb,
        top_alpha: f32,
    ) {
        if points.len() < 2 || top_alpha <= 0.002 {
            return;
        }
        let lut = blend_lut();
        let base_iy = (baseline_y.ceil() as i32).min(self.height - 1);
        let seg_count = points.len() - 1;
        for (seg_idx, seg) in points.windows(2).enumerate() {
            let (mut x0, mut y0) = seg[0];
            let (mut x1, mut y1) = seg[1];
            if x1 < x0 {
                std::mem::swap(&mut x0, &mut x1);
                std::mem::swap(&mut y0, &mut y1);
            }
            let span = x1 - x0;
            if span <= 1e-4 {
                continue;
            }
            let is_last = seg_idx + 1 == seg_count;
            let ix0 = (x0.floor() as i32).max(0);
            let ix1 = (x1.ceil() as i32).min(self.width.saturating_sub(1));
            for px in ix0..=ix1 {
                let fx = px as f32 + 0.5;
                // Half-open `[x0, x1)` for non-final segments avoids 1px vertical double-blends
                // whenever vertices land on exact pixel centers (100% / 300% DPI).
                if fx < x0 || (is_last && fx > x1) || (!is_last && fx >= x1) {
                    continue;
                }
                let t = ((fx - x0) / span).clamp(0.0, 1.0);
                let y_top = y0 + (y1 - y0) * t;
                let total_h = (baseline_y - y_top).max(1.0);
                let iy0 = (y_top.floor() as i32).max(0);
                for py in iy0..=base_iy {
                    let fy = py as f32 + 0.5;
                    let edge_cov = (fy - y_top + 0.5).clamp(0.0, 1.0);
                    let frac = (1.0 - (fy - y_top) / total_h).clamp(0.0, 1.0);
                    let cov = edge_cov * top_alpha * frac * frac;
                    if cov > 0.002 {
                        self.blend_at(px, py, color, cov, lut);
                    }
                }
            }
        }
    }

    /// Blits a pre-rendered straight-alpha brand sprite onto the surface.
    pub(super) fn blit_rgba_sprite(&mut self, dst_x: i32, dst_y: i32, sprite: &BrandSprite) {
        self.blit_rgba_pixels(dst_x, dst_y, sprite.size, &sprite.rgba);
    }

    /// Blits a square `size × size` straight-alpha `0xAA_RR_GG_BB` pixel buffer onto the surface.
    pub(super) fn blit_rgba_pixels(&mut self, dst_x: i32, dst_y: i32, size: u32, rgba: &[u32]) {
        let sw = size as i32;
        let usize_sz = size as usize;
        if size == 0 || rgba.len() != usize_sz.saturating_mul(usize_sz) {
            return;
        }
        let lut = blend_lut();
        for sy in 0..sw {
            let dy = dst_y + sy;
            if dy < 0 || dy >= self.height {
                continue;
            }
            let src_row = (sy as usize) * usize_sz;
            let dst_row = (dy as usize) * (self.width as usize);
            for sx in 0..sw {
                let dx = dst_x + sx;
                if dx < 0 || dx >= self.width {
                    continue;
                }
                let p = rgba[src_row + (sx as usize)];
                let a = (p >> 24) & 0xFF;
                if a == 0 {
                    continue;
                }
                let r = ((p >> 16) & 0xFF) as u8;
                let g = ((p >> 8) & 0xFF) as u8;
                let b = (p & 0xFF) as u8;
                let idx = dst_row + (dx as usize);
                if let Some(slot) = self.pixels.get_mut(idx) {
                    if a == 255 {
                        *slot = 0xFF00_0000 | (p & 0x00FF_FFFF);
                    } else {
                        *slot = blend_pixel_linear(*slot, Rgb(r, g, b), a as f32 / 255.0, lut);
                    }
                }
            }
        }
    }
}

#[inline]
pub(super) fn dist_point_segment(px: f32, py: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-8 {
        return (px - x1).hypot(py - y1);
    }
    let t = (((px - x1) * dx + (py - y1) * dy) / len_sq).clamp(0.0, 1.0);
    let qx = x1 + t * dx;
    let qy = y1 + t * dy;
    (px - qx).hypot(py - qy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aa_primitives_stay_in_bounds_and_preserve_linear_symmetry() {
        let mut buf = vec![pack_opaque_bgra(Rgb(16, 17, 20)); 128 * 128];
        let mut s = Surface::new(&mut buf, 128, 128);
        s.aa_round_rect(
            -4.0,
            -4.0,
            64.0,
            40.0,
            8.0,
            Some(Rgb(30, 32, 38)),
            Some(Rgb(90, 94, 104)),
            1.0,
        );
        s.aa_circle(64.0, 64.0, 20.0, Some(Rgb(232, 91, 63)), None, 1.0);
        s.aa_polyline(
            &[(10.0, 100.0), (40.0, 80.0), (80.0, 110.0), (120.0, 70.0)],
            1.6,
            Rgb(245, 240, 230),
        );
        s.aa_area_fill(
            &[(10.0, 100.0), (120.0, 70.0)],
            120.0,
            Rgb(232, 91, 63),
            0.2,
        );

        // Center of circle must match exact fill color.
        assert_eq!(buf[64 * 128 + 64], pack_opaque_bgra(Rgb(232, 91, 63)));
        // Circle must be horizontally symmetric around cx = 64.0 (pixel centers 63.5 & 64.5).
        assert_eq!(buf[64 * 128 + 45], buf[64 * 128 + 82]);
    }
}
