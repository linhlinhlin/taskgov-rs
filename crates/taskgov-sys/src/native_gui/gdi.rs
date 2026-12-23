//! RAII persistent 32-bit DIB backbuffer, hybrid SDF AA + ClearType GDI compositing,
//! native `HICON` generation, and zero-copy 24-bit BMP snapshot export.
//!
//! All Win32 handles (`HDC`, `HBITMAP`, `HFONT`, `HICON`) are managed by deterministic `Drop`
//! guards so long-running 24/7 sessions maintain strictly `0` per-frame GDI handle allocations
//! and zero kernel bitmap churn.

use core::mem::{size_of, zeroed};
use core::ptr;
use std::fs::File;
use std::io::Write;
use std::path::Path;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    DrawTextW, GdiFlush, GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextColor, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, FF_MODERN, FF_SWISS, FIXED_PITCH, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HBITMAP, HDC,
    HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT, VARIABLE_PITCH,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, HICON, ICONINFO,
};

use super::aa::Surface;
use super::app_icons::AppIconCache;
use super::brand_vec::{
    build_icon_and_mask, render_taskgov_brand_sprite, render_taskgov_icon_premul_bgra, BrandSprite,
};
use super::{DrawOp, FontTier};
use crate::{SysError, SysResult};

pub(super) struct OwnedFont(pub(super) HFONT);
impl Drop for OwnedFont {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }
}

pub(super) struct OwnedBitmap(pub(super) HBITMAP);
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }
}

pub(super) struct OwnedMemDc(pub(super) HDC);
impl Drop for OwnedMemDc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

pub(super) struct OwnedIcon(pub(super) HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

pub(super) struct WindowDc {
    pub(super) hwnd: HWND,
    pub(super) hdc: HDC,
}
impl Drop for WindowDc {
    fn drop(&mut self) {
        if !self.hdc.is_null() {
            unsafe {
                let _ = ReleaseDC(self.hwnd, self.hdc);
            }
        }
    }
}

/// RAII guard restoring a previous GDI object into `hdc` on scope exit or panic unwind.
pub(super) struct SelectedGdiObj {
    pub(super) hdc: HDC,
    pub(super) prev: HGDIOBJ,
}
impl Drop for SelectedGdiObj {
    fn drop(&mut self) {
        let hgdi_error = (-1isize) as HGDIOBJ;
        if !self.hdc.is_null() && !self.prev.is_null() && self.prev != hgdi_error {
            unsafe {
                let _ = SelectObject(self.hdc, self.prev);
            }
        }
    }
}

/// Persistent top-down 32-bit `BGRA` `CreateDIBSection` backbuffer reused across frames so
/// `wtm gui` performs ZERO per-frame kernel bitmap allocations/frees.
pub(super) struct PersistentBackBuffer {
    pub(super) mem_dc: OwnedMemDc,
    dib: OwnedBitmap,
    prev_bmp: HGDIOBJ,
    bits: *mut u32,
    pub(super) width: i32,
    pub(super) height: i32,
}

impl PersistentBackBuffer {
    pub(super) fn create(ref_dc: HDC, width: i32, height: i32) -> SysResult<Self> {
        let w = width.max(1);
        let h = height.max(1);
        let raw_dc = unsafe { CreateCompatibleDC(ref_dc) };
        if raw_dc.is_null() {
            return Err(SysError::InvalidHandle {
                api: "CreateCompatibleDC(BackBuffer)",
            });
        }
        let mem_dc = OwnedMemDc(raw_dc);
        let (dib, bits) = create_top_down_dib(mem_dc.0, w, h)?;
        let prev_bmp = unsafe { SelectObject(mem_dc.0, dib.0 as HGDIOBJ) };
        let hgdi_error = (-1isize) as HGDIOBJ;
        if prev_bmp.is_null() || prev_bmp == hgdi_error {
            return Err(SysError::InvalidHandle {
                api: "SelectObject(BackBuffer::create)",
            });
        }
        Ok(Self {
            mem_dc,
            dib,
            prev_bmp,
            bits,
            width: w,
            height: h,
        })
    }

    pub(super) fn ensure_size(&mut self, width: i32, height: i32) -> SysResult<()> {
        let w = width.max(1);
        let h = height.max(1);
        if self.width == w && self.height == h {
            return Ok(());
        }
        unsafe {
            let _ = GdiFlush();
        }
        let (new_dib, new_bits) = create_top_down_dib(self.mem_dc.0, w, h)?;
        let prev = unsafe { SelectObject(self.mem_dc.0, new_dib.0 as HGDIOBJ) };
        let hgdi_error = (-1isize) as HGDIOBJ;
        if prev.is_null() || prev == hgdi_error {
            return Err(SysError::InvalidHandle {
                api: "SelectObject(BackBuffer::ensure_size)",
            });
        }
        // `self.dib` is now deselected and drops cleanly right here.
        self.dib = new_dib;
        self.bits = new_bits;
        self.width = w;
        self.height = h;
        Ok(())
    }

    /// Returns a mutable slice over all `width * height` top-down `BGRA` pixels.
    #[inline]
    pub(super) fn pixels_mut(&mut self) -> &mut [u32] {
        let len = (self.width.max(0) as usize).saturating_mul(self.height.max(0) as usize);
        unsafe { core::slice::from_raw_parts_mut(self.bits, len) }
    }

    /// Returns an immutable slice over all `width * height` top-down `BGRA` pixels.
    #[inline]
    pub(super) fn pixels(&self) -> &[u32] {
        let len = (self.width.max(0) as usize).saturating_mul(self.height.max(0) as usize);
        unsafe { core::slice::from_raw_parts(self.bits, len) }
    }
}

impl Drop for PersistentBackBuffer {
    fn drop(&mut self) {
        let hgdi_error = (-1isize) as HGDIOBJ;
        if !self.mem_dc.0.is_null() && !self.prev_bmp.is_null() && self.prev_bmp != hgdi_error {
            unsafe {
                let _ = SelectObject(self.mem_dc.0, self.prev_bmp);
            }
            self.prev_bmp = ptr::null_mut();
        }
        // Rust drops fields in declaration order (`mem_dc`, then `dib`); deselecting `dib`
        // above guarantees `DeleteObject(dib)` succeeds cleanly even after `DeleteDC(mem_dc)`.
    }
}

fn create_top_down_dib(hdc: HDC, width: i32, height: i32) -> SysResult<(OwnedBitmap, *mut u32)> {
    let mut bmi: BITMAPINFO = unsafe { zeroed() };
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = width;
    bmi.bmiHeader.biHeight = -height; // negative => top-down DIB matching Surface row order
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits_ptr: *mut core::ffi::c_void = ptr::null_mut();
    let raw_bmp =
        unsafe { CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits_ptr, ptr::null_mut(), 0) };
    if raw_bmp.is_null() || bits_ptr.is_null() {
        if !raw_bmp.is_null() {
            unsafe {
                let _ = DeleteObject(raw_bmp as HGDIOBJ);
            }
        }
        return Err(SysError::InvalidHandle {
            api: "CreateDIBSection(BackBuffer)",
        });
    }
    Ok((OwnedBitmap(raw_bmp), bits_ptr.cast::<u32>()))
}

/// Builds a crisp 32-bit premultiplied-alpha Win32 `HICON` from The Wiii Lab × TaskGov emblem.
pub(super) fn create_taskgov_hicon(size: u32) -> Option<OwnedIcon> {
    let sz = size.clamp(16, 64) as i32;
    let pixels = render_taskgov_icon_premul_bgra(sz as u32);
    let screen_dc = unsafe { GetDC(ptr::null_mut()) };
    if screen_dc.is_null() {
        return None;
    }
    let _win_dc = WindowDc {
        hwnd: ptr::null_mut(),
        hdc: screen_dc,
    };
    let (color_bmp, bits) = create_top_down_dib(screen_dc, sz, sz).ok()?;
    unsafe {
        ptr::copy_nonoverlapping(pixels.as_ptr(), bits, pixels.len());
    }
    let mask_bits = build_icon_and_mask(&pixels, sz as u32);
    let mask_raw = unsafe { CreateBitmap(sz, sz, 1, 1, mask_bits.as_ptr().cast()) };
    if mask_raw.is_null() {
        return None;
    }
    let mask_bmp = OwnedBitmap(mask_raw);
    let info = ICONINFO {
        fIcon: 1,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp.0,
        hbmColor: color_bmp.0,
    };
    let icon = unsafe { CreateIconIndirect(&info) };
    if icon.is_null() {
        None
    } else {
        Some(OwnedIcon(icon))
    }
}

pub(super) struct FontSet {
    pub(super) dpi: u32,
    pub(super) ui_small: OwnedFont,
    pub(super) ui_small_bold: OwnedFont,
    pub(super) ui_body: OwnedFont,
    pub(super) ui_bold: OwnedFont,
    pub(super) ui_title: OwnedFont,
    pub(super) ui_hero: OwnedFont,
    pub(super) mono_small: OwnedFont,
    pub(super) mono_body: OwnedFont,
    pub(super) mono_title: OwnedFont,
}

fn scale_px(v: i32, dpi: u32) -> i32 {
    let sign = if v < 0 { -1 } else { 1 };
    sign * ((v.abs() * dpi as i32 + 48) / 96).max(1)
}

impl FontSet {
    /// Creates a DPI-scaled font hierarchy using Windows 11 optical `Segoe UI Variable` &
    /// `Cascadia Mono` (Win32 cleanly falls back to `Segoe UI` / `Consolas` on older systems).
    pub(super) fn create_for_dpi(dpi: u32) -> Self {
        let d = dpi.max(96);
        let ui_pitch = (VARIABLE_PITCH as u32) | (FF_SWISS as u32);
        let mono_pitch = (FIXED_PITCH as u32) | (FF_MODERN as u32);
        Self {
            dpi: d,
            ui_small: create_gdi_font(
                scale_px(-12, d),
                FW_NORMAL as i32,
                ui_pitch,
                "Segoe UI Variable Small",
            ),
            ui_small_bold: create_gdi_font(
                scale_px(-12, d),
                FW_SEMIBOLD as i32,
                ui_pitch,
                "Segoe UI Variable Small",
            ),
            ui_body: create_gdi_font(
                scale_px(-14, d),
                FW_NORMAL as i32,
                ui_pitch,
                "Segoe UI Variable Text",
            ),
            ui_bold: create_gdi_font(
                scale_px(-14, d),
                FW_SEMIBOLD as i32,
                ui_pitch,
                "Segoe UI Variable Text",
            ),
            ui_title: create_gdi_font(
                scale_px(-19, d),
                FW_SEMIBOLD as i32,
                ui_pitch,
                "Segoe UI Variable Display",
            ),
            ui_hero: create_gdi_font(
                scale_px(-26, d),
                FW_BOLD as i32,
                ui_pitch,
                "Segoe UI Variable Display",
            ),
            mono_small: create_gdi_font(
                scale_px(-12, d),
                FW_NORMAL as i32,
                mono_pitch,
                "Cascadia Mono",
            ),
            mono_body: create_gdi_font(
                scale_px(-13, d),
                FW_NORMAL as i32,
                mono_pitch,
                "Cascadia Mono",
            ),
            mono_title: create_gdi_font(
                scale_px(-20, d),
                FW_BOLD as i32,
                mono_pitch,
                "Cascadia Mono",
            ),
        }
    }

    pub(super) fn select(&self, size: FontTier, bold: bool, mono: bool) -> HFONT {
        if mono {
            match size {
                FontTier::Small => self.mono_small.0,
                FontTier::Body => self.mono_body.0,
                FontTier::Title | FontTier::Hero => self.mono_title.0,
            }
        } else {
            match (size, bold) {
                (FontTier::Small, false) => self.ui_small.0,
                (FontTier::Small, true) => self.ui_small_bold.0,
                (FontTier::Body, false) => self.ui_body.0,
                (FontTier::Body, true) => self.ui_bold.0,
                (FontTier::Title, _) => self.ui_title.0,
                (FontTier::Hero, _) => self.ui_hero.0,
            }
        }
    }

    pub(super) fn all_raw(&self) -> [HFONT; 9] {
        [
            self.ui_small.0,
            self.ui_small_bold.0,
            self.ui_body.0,
            self.ui_bold.0,
            self.ui_title.0,
            self.ui_hero.0,
            self.mono_small.0,
            self.mono_body.0,
            self.mono_title.0,
        ]
    }
}

/// Realizes every font in `fonts` onto the persistent DIB once so Windows ClearType font caches
/// reach steady state before tick 0 (`0` mid-soak GDI delta).
pub(super) fn prewarm_font_set(bb: &PersistentBackBuffer, fonts: &FontSet) {
    let sample: Vec<u16> = "TaskGov Tiến trình Hiệu năng 0123.4% > — Đang dùng"
        .encode_utf16()
        .collect();
    for font in fonts.all_raw() {
        if !font.is_null() {
            let _f_sel = SelectedGdiObj {
                hdc: bb.mem_dc.0,
                prev: unsafe { SelectObject(bb.mem_dc.0, font as HGDIOBJ) },
            };
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 128,
                bottom: 32,
            };
            unsafe {
                let _ = DrawTextW(
                    bb.mem_dc.0,
                    sample.as_ptr(),
                    sample.len() as i32,
                    &mut rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
            }
        }
    }
    unsafe {
        let _ = GdiFlush();
    }
}

pub(super) fn create_gdi_font(
    height: i32,
    weight: i32,
    pitch_family: u32,
    face: &str,
) -> OwnedFont {
    let wide: Vec<u16> = face.encode_utf16().chain(core::iter::once(0)).collect();
    let raw = unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            pitch_family,
            wide.as_ptr(),
        )
    };
    OwnedFont(raw)
}

/// Bounded FIFO sprite cache for rasterized living Wiii Lab × TaskGov emblems (`<= 12` slots).
#[derive(Default)]
pub(super) struct BrandCache {
    entries: Vec<BrandSprite>,
}

impl BrandCache {
    pub(super) fn get_or_render(
        &mut self,
        size: u32,
        is_dark: bool,
        armed: bool,
        paused: bool,
        load_step: u8,
    ) -> &BrandSprite {
        let step = load_step.min(16);
        if let Some(pos) = self.entries.iter().position(|e| {
            e.size == size
                && e.is_dark == is_dark
                && e.armed == armed
                && e.paused == paused
                && e.load_step == step
        }) {
            return &self.entries[pos];
        }
        if self.entries.len() >= 12 {
            self.entries.remove(0);
        }
        self.entries.push(render_taskgov_brand_sprite(
            size, is_dark, armed, paused, step, false,
        ));
        // Just pushed, guaranteed non-empty.
        &self.entries[self.entries.len() - 1]
    }
}

/// Executes `ops` in exact z-order onto the persistent DIB using gamma-correct analytical SDF
/// anti-aliasing for vector geometry and Windows ClearType for typography, synchronizing with
/// `GdiFlush()` only on GDI -> CPU transitions.
pub(super) fn paint_draw_ops_hybrid(
    bb: &mut PersistentBackBuffer,
    fonts: &FontSet,
    brands: &mut BrandCache,
    app_icons: &mut AppIconCache,
    dpi: u32,
    ops: &[DrawOp],
) {
    let sc = dpi.max(96) as f32 / 96.0;
    let si = |v: i32| -> i32 { (v as f32 * sc).round() as i32 };
    let sf = |v: f32| -> f32 { v * sc };

    unsafe {
        SetBkMode(bb.mem_dc.0, TRANSPARENT as i32);
    }

    let mut gdi_dirty = false;
    let mut pt_scratch: Vec<(f32, f32)> = Vec::with_capacity(64);
    let mut wide_scratch: Vec<u16> = Vec::with_capacity(128);

    for op in ops {
        match op {
            DrawOp::Text {
                x,
                y,
                w,
                h,
                text,
                color,
                bold,
                mono,
                size,
                align_right,
                align_center,
            } => {
                let font = fonts.select(*size, *bold, *mono);
                let _font_sel = if !font.is_null() {
                    Some(SelectedGdiObj {
                        hdc: bb.mem_dc.0,
                        prev: unsafe { SelectObject(bb.mem_dc.0, font as HGDIOBJ) },
                    })
                } else {
                    None
                };
                let sx = si(*x);
                let sy = si(*y);
                let mut rc = RECT {
                    left: sx,
                    top: sy,
                    right: sx.saturating_add(si(*w)),
                    bottom: sy.saturating_add(si(*h)),
                };
                wide_scratch.clear();
                wide_scratch.extend(text.encode_utf16());
                let align = if *align_center {
                    DT_CENTER
                } else if *align_right {
                    DT_RIGHT
                } else {
                    DT_LEFT
                };
                unsafe {
                    SetTextColor(bb.mem_dc.0, color.to_colorref());
                    let _ = DrawTextW(
                        bb.mem_dc.0,
                        wide_scratch.as_ptr(),
                        wide_scratch.len() as i32,
                        &mut rc,
                        align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                }
                gdi_dirty = true;
            }
            _ => {
                if gdi_dirty {
                    unsafe {
                        let _ = GdiFlush();
                    }
                    gdi_dirty = false;
                }
                let bw = bb.width;
                let bh = bb.height;
                let mut surf = Surface::new(bb.pixels_mut(), bw, bh);
                match op {
                    DrawOp::FillRect { x, y, w, h, color } => {
                        surf.fill_rect(si(*x), si(*y), si(*w), si(*h), *color);
                    }
                    DrawOp::StrokeRect { x, y, w, h, color } => {
                        surf.stroke_rect(si(*x), si(*y), si(*w), si(*h), *color);
                    }
                    DrawOp::RoundRect {
                        x,
                        y,
                        w,
                        h,
                        radius,
                        fill,
                        stroke,
                    } => {
                        surf.aa_round_rect(
                            sf(*x as f32),
                            sf(*y as f32),
                            sf(*w as f32),
                            sf(*h as f32),
                            sf(*radius as f32),
                            *fill,
                            *stroke,
                            sc.max(1.0),
                        );
                    }
                    DrawOp::Circle {
                        cx,
                        cy,
                        r,
                        fill,
                        stroke,
                    } => {
                        surf.aa_circle(
                            sf(*cx as f32 + 0.5),
                            sf(*cy as f32 + 0.5),
                            sf((*r).max(1) as f32),
                            *fill,
                            *stroke,
                            sc.max(1.0),
                        );
                    }
                    DrawOp::CircleAa {
                        cx,
                        cy,
                        r,
                        fill,
                        stroke,
                        stroke_w,
                    } => {
                        surf.aa_circle(sf(*cx), sf(*cy), sf(*r), *fill, *stroke, sf(*stroke_w));
                    }
                    DrawOp::Line {
                        x1,
                        y1,
                        x2,
                        y2,
                        color,
                    } => {
                        surf.aa_line(
                            sf(*x1 as f32 + 0.5),
                            sf(*y1 as f32 + 0.5),
                            sf(*x2 as f32 + 0.5),
                            sf(*y2 as f32 + 0.5),
                            sc.max(1.0),
                            *color,
                        );
                    }
                    DrawOp::Polyline {
                        points,
                        color,
                        width,
                    } => {
                        pt_scratch.clear();
                        pt_scratch.extend(
                            points
                                .iter()
                                .map(|&(px, py)| (sf(px as f32 + 0.5), sf(py as f32 + 0.5))),
                        );
                        surf.aa_polyline(&pt_scratch, sf((*width).max(1) as f32), *color);
                    }
                    DrawOp::PolylineAa {
                        points,
                        color,
                        width,
                    } => {
                        pt_scratch.clear();
                        pt_scratch.extend(points.iter().map(|&(px, py)| (sf(px), sf(py))));
                        surf.aa_polyline(&pt_scratch, sf(*width), *color);
                    }
                    DrawOp::AreaFill {
                        points,
                        baseline_y,
                        color,
                        top_alpha,
                    } => {
                        pt_scratch.clear();
                        pt_scratch.extend(
                            points
                                .iter()
                                .map(|&(px, py)| (sf(px as f32 + 0.5), sf(py as f32 + 0.5))),
                        );
                        surf.aa_area_fill(
                            &pt_scratch,
                            sf(*baseline_y as f32),
                            *color,
                            *top_alpha as f32 / 255.0,
                        );
                    }
                    DrawOp::BrandMark {
                        x,
                        y,
                        size,
                        is_dark,
                        armed,
                        load_norm,
                        paused,
                    } => {
                        let phys_sz = si(*size).clamp(12, 256) as u32;
                        let step = (load_norm.clamp(0.0, 1.0) * 16.0).round() as u8;
                        let sprite = brands.get_or_render(phys_sz, *is_dark, *armed, *paused, step);
                        surf.blit_rgba_sprite(si(*x), si(*y), sprite);
                    }
                    DrawOp::AppIcon {
                        x,
                        y,
                        size,
                        path,
                        fallback_color,
                    } => {
                        let phys_sz = si(*size).clamp(16, 48);
                        app_icons.blit_or_fallback(
                            &mut surf,
                            si(*x),
                            si(*y),
                            phys_sz,
                            path,
                            *fallback_color,
                        );
                    }
                    DrawOp::Text { .. } => {}
                }
            }
        }
    }
    if gdi_dirty {
        unsafe {
            let _ = GdiFlush();
        }
    }
}

/// Packs the persistent top-down 32-bit `BGRA` DIB directly into an uncompressed 24-bit BMP file
/// with zero `GetDIBits` syscall overhead.
pub(super) fn write_dib_bmp_from_backbuffer(
    bb: &PersistentBackBuffer,
    path: &Path,
) -> SysResult<()> {
    unsafe {
        let _ = GdiFlush();
    }
    let w = bb.width.max(1) as usize;
    let h = bb.height.max(1) as usize;
    let row_bytes = w.checked_mul(3).ok_or(SysError::InvalidHandle {
        api: "write_dib_bmp(width_overflow)",
    })?;
    let row_stride = row_bytes
        .div_ceil(4)
        .checked_mul(4)
        .ok_or(SysError::InvalidHandle {
            api: "write_dib_bmp(stride_overflow)",
        })?;
    let pixel_bytes = row_stride.checked_mul(h).ok_or(SysError::InvalidHandle {
        api: "write_dib_bmp(size_overflow)",
    })?;
    let pixel_bytes_u32 = u32::try_from(pixel_bytes).map_err(|_| SysError::InvalidHandle {
        api: "write_dib_bmp(u32_overflow)",
    })?;
    let file_size = 54u32
        .checked_add(pixel_bytes_u32)
        .ok_or(SysError::InvalidHandle {
            api: "write_dib_bmp(file_size_overflow)",
        })?;

    let src = bb.pixels();
    let mut out = vec![0u8; pixel_bytes];
    for y in 0..h {
        // Flip top-down DIB to standard bottom-up 24-bit BMP row order.
        let src_row = (h - 1 - y) * w;
        let dst_row = y * row_stride;
        for x in 0..w {
            let p = src[src_row + x];
            let di = dst_row + x * 3;
            out[di] = (p & 0xFF) as u8;
            out[di + 1] = ((p >> 8) & 0xFF) as u8;
            out[di + 2] = ((p >> 16) & 0xFF) as u8;
        }
    }

    let mut header = [0u8; 54];
    header[0..2].copy_from_slice(b"BM");
    header[2..6].copy_from_slice(&file_size.to_le_bytes());
    header[10..14].copy_from_slice(&54u32.to_le_bytes());
    header[14..18].copy_from_slice(&40u32.to_le_bytes());
    header[18..22].copy_from_slice(&(w as i32).to_le_bytes());
    header[22..26].copy_from_slice(&(h as i32).to_le_bytes());
    header[26..28].copy_from_slice(&1u16.to_le_bytes());
    header[28..30].copy_from_slice(&24u16.to_le_bytes());
    header[34..38].copy_from_slice(&pixel_bytes_u32.to_le_bytes());

    let mut f = File::create(path).map_err(|_| SysError::InvalidHandle {
        api: "File::create(bmp_screenshot)",
    })?;
    f.write_all(&header)
        .and_then(|()| f.write_all(&out))
        .map_err(|_| SysError::InvalidHandle {
            api: "File::write_all(bmp_screenshot)",
        })?;
    Ok(())
}
