//! RAII Win32 GDI drawing execution, per-frame brush/pen caching, and 24-bit BMP snapshot export.
//!
//! Every GDI object created during a frame (`HBRUSH`, `HPEN`, `HBITMAP`, `HDC`) is wrapped in
//! a deterministic `Drop` guard and restored via [`SelectedGdiObj`] before deletion so long-running
//! 24/7 sessions maintain strictly `0` GDI object handle leaks.

use core::mem::{size_of, zeroed};
use core::ptr;
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::Path;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, CreatePen, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, Ellipse, FillRect,
    GetDIBits, GetStockObject, LineTo, MoveToEx, Polyline, ReleaseDC, RoundRect, SelectObject,
    SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, HPEN, NULL_BRUSH, NULL_PEN,
    OUT_DEFAULT_PRECIS, PS_SOLID, TRANSPARENT,
};

use super::{DrawOp, FontTier};
use crate::{SysError, SysResult};

pub(super) struct OwnedBrush(pub(super) HBRUSH);
impl Drop for OwnedBrush {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }
}

pub(super) struct OwnedPen(pub(super) HPEN);
impl Drop for OwnedPen {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }
}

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
        if !self.hdc.is_null() && !self.prev.is_null() {
            unsafe {
                let _ = SelectObject(self.hdc, self.prev);
            }
        }
    }
}

pub(super) struct FontSet {
    pub(super) ui_small: OwnedFont,
    pub(super) ui_body: OwnedFont,
    pub(super) ui_bold: OwnedFont,
    pub(super) ui_title: OwnedFont,
    pub(super) mono_small: OwnedFont,
    pub(super) mono_body: OwnedFont,
}

impl FontSet {
    pub(super) fn select(&self, size: FontTier, bold: bool, mono: bool) -> HFONT {
        if mono {
            match size {
                FontTier::Small => self.mono_small.0,
                FontTier::Body | FontTier::Title => self.mono_body.0,
            }
        } else {
            match (size, bold) {
                (FontTier::Small, false) => self.ui_small.0,
                (FontTier::Small, true) => self.ui_bold.0,
                (FontTier::Body, false) => self.ui_body.0,
                (FontTier::Body, true) => self.ui_bold.0,
                (FontTier::Title, _) => self.ui_title.0,
            }
        }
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

/// Frame-local GDI resource cache that drops every brush/pen deterministically when painting ends.
struct FrameGdiCache {
    brushes: HashMap<u32, OwnedBrush>,
    pens: HashMap<(u32, i32), OwnedPen>,
}

impl FrameGdiCache {
    fn new() -> Self {
        Self {
            brushes: HashMap::with_capacity(16),
            pens: HashMap::with_capacity(16),
        }
    }

    fn brush(&mut self, colorref: u32) -> HBRUSH {
        self.brushes
            .entry(colorref)
            .or_insert_with(|| OwnedBrush(unsafe { CreateSolidBrush(colorref) }))
            .0
    }

    fn pen(&mut self, colorref: u32, width: i32) -> HPEN {
        let w = width.max(1);
        self.pens
            .entry((colorref, w))
            .or_insert_with(|| OwnedPen(unsafe { CreatePen(PS_SOLID, w, colorref) }))
            .0
    }
}

pub(super) fn paint_draw_ops(hdc: HDC, fonts: &FontSet, ops: &[DrawOp]) {
    unsafe {
        SetBkMode(hdc, TRANSPARENT as i32);
    }
    let null_brush = unsafe { GetStockObject(NULL_BRUSH) };
    let null_pen = unsafe { GetStockObject(NULL_PEN) };
    let mut cache = FrameGdiCache::new();

    for op in ops {
        match op {
            DrawOp::FillRect { x, y, w, h, color } => {
                let br = cache.brush(color.to_colorref());
                if !br.is_null() {
                    let rc = RECT {
                        left: *x,
                        top: *y,
                        right: x.saturating_add(*w),
                        bottom: y.saturating_add(*h),
                    };
                    unsafe {
                        let _ = FillRect(hdc, &rc, br);
                    }
                }
            }
            DrawOp::StrokeRect { x, y, w, h, color } => {
                let pen = cache.pen(color.to_colorref(), 1);
                if !pen.is_null() {
                    let _pen_sel = SelectedGdiObj {
                        hdc,
                        prev: unsafe { SelectObject(hdc, pen as HGDIOBJ) },
                    };
                    let r = x.saturating_add(*w).saturating_sub(1);
                    let b = y.saturating_add(*h).saturating_sub(1);
                    let pts = [
                        POINT { x: *x, y: *y },
                        POINT { x: r, y: *y },
                        POINT { x: r, y: b },
                        POINT { x: *x, y: b },
                        POINT { x: *x, y: *y },
                    ];
                    unsafe {
                        let _ = Polyline(hdc, pts.as_ptr(), pts.len() as i32);
                    }
                }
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
                let br_obj = match fill {
                    Some(c) => cache.brush(c.to_colorref()) as HGDIOBJ,
                    None => null_brush,
                };
                let pen_obj = match stroke {
                    Some(c) => cache.pen(c.to_colorref(), 1) as HGDIOBJ,
                    None => null_pen,
                };
                if !br_obj.is_null() && !pen_obj.is_null() {
                    let _br_sel = SelectedGdiObj {
                        hdc,
                        prev: unsafe { SelectObject(hdc, br_obj) },
                    };
                    let _pen_sel = SelectedGdiObj {
                        hdc,
                        prev: unsafe { SelectObject(hdc, pen_obj) },
                    };
                    let diam = (*radius).max(0).saturating_mul(2);
                    unsafe {
                        let _ = RoundRect(
                            hdc,
                            *x,
                            *y,
                            x.saturating_add(*w),
                            y.saturating_add(*h),
                            diam,
                            diam,
                        );
                    }
                }
            }
            DrawOp::Circle {
                cx,
                cy,
                r,
                fill,
                stroke,
            } => {
                let rad = (*r).max(1);
                if rad == 1 && stroke.is_none() {
                    // Win32 `Ellipse` with `NULL_PEN` shrinks interior fills by 1px per side,
                    // collapsing r=1 to zero pixels. Render a razor-sharp 2x2 LED pixel instead.
                    if let Some(c) = fill {
                        let br = cache.brush(c.to_colorref());
                        if !br.is_null() {
                            let rc = RECT {
                                left: *cx,
                                top: *cy,
                                right: cx.saturating_add(2),
                                bottom: cy.saturating_add(2),
                            };
                            unsafe {
                                let _ = FillRect(hdc, &rc, br);
                            }
                        }
                    }
                    continue;
                }
                let br_obj = match fill {
                    Some(c) => cache.brush(c.to_colorref()) as HGDIOBJ,
                    None => null_brush,
                };
                let pen_obj = match stroke {
                    Some(c) => cache.pen(c.to_colorref(), 1) as HGDIOBJ,
                    None => null_pen,
                };
                if !br_obj.is_null() && !pen_obj.is_null() {
                    let _br_sel = SelectedGdiObj {
                        hdc,
                        prev: unsafe { SelectObject(hdc, br_obj) },
                    };
                    let _pen_sel = SelectedGdiObj {
                        hdc,
                        prev: unsafe { SelectObject(hdc, pen_obj) },
                    };
                    let pad = if stroke.is_some() { 0 } else { 1 };
                    unsafe {
                        let _ = Ellipse(
                            hdc,
                            cx.saturating_sub(rad),
                            cy.saturating_sub(rad),
                            cx.saturating_add(rad).saturating_add(pad),
                            cy.saturating_add(rad).saturating_add(pad),
                        );
                    }
                }
            }
            DrawOp::Line {
                x1,
                y1,
                x2,
                y2,
                color,
            } => {
                let pen = cache.pen(color.to_colorref(), 1);
                if !pen.is_null() {
                    let _pen_sel = SelectedGdiObj {
                        hdc,
                        prev: unsafe { SelectObject(hdc, pen as HGDIOBJ) },
                    };
                    unsafe {
                        let _ = MoveToEx(hdc, *x1, *y1, ptr::null_mut());
                        let _ = LineTo(hdc, *x2, *y2);
                    }
                }
            }
            DrawOp::Polyline {
                points,
                color,
                width,
            } => {
                if points.len() >= 2 {
                    let pen = cache.pen(color.to_colorref(), *width);
                    if !pen.is_null() {
                        let _pen_sel = SelectedGdiObj {
                            hdc,
                            prev: unsafe { SelectObject(hdc, pen as HGDIOBJ) },
                        };
                        let pts: Vec<POINT> = points.iter().map(|&(x, y)| POINT { x, y }).collect();
                        unsafe {
                            let _ = Polyline(hdc, pts.as_ptr(), pts.len() as i32);
                        }
                    }
                }
            }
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
            } => {
                let font = fonts.select(*size, *bold, *mono);
                let _font_sel = if !font.is_null() {
                    Some(SelectedGdiObj {
                        hdc,
                        prev: unsafe { SelectObject(hdc, font as HGDIOBJ) },
                    })
                } else {
                    None
                };
                let mut rc = RECT {
                    left: *x,
                    top: *y,
                    right: x.saturating_add(*w),
                    bottom: y.saturating_add(*h),
                };
                let wide: Vec<u16> = text.encode_utf16().collect();
                let align = if *align_right { DT_RIGHT } else { DT_LEFT };
                unsafe {
                    SetTextColor(hdc, color.to_colorref());
                    let _ = DrawTextW(
                        hdc,
                        wide.as_ptr(),
                        wide.len() as i32,
                        &mut rc,
                        align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }
            }
        }
    }
}

/// Captures an already-rendered compatible `HBITMAP` into an uncompressed 24-bit Windows BMP file.
pub(super) fn write_dib_bmp(
    hdc: HDC,
    hbmp: HBITMAP,
    width: i32,
    height: i32,
    path: &Path,
) -> SysResult<()> {
    let w = width.max(1) as usize;
    let h = height.max(1) as usize;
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

    let mut bmi: BITMAPINFO = unsafe { zeroed() };
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w as i32;
    bmi.bmiHeader.biHeight = h as i32; // bottom-up standard BMP
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 24;
    bmi.bmiHeader.biCompression = BI_RGB;
    bmi.bmiHeader.biSizeImage = pixel_bytes_u32;

    let mut pixels = vec![0u8; pixel_bytes];
    let lines = unsafe {
        GetDIBits(
            hdc,
            hbmp,
            0,
            h as u32,
            pixels.as_mut_ptr() as *mut _,
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines != h as i32 {
        return Err(SysError::InvalidHandle {
            api: "GetDIBits(NativeWindow)",
        });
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
        .and_then(|()| f.write_all(&pixels))
        .map_err(|_| SysError::InvalidHandle {
            api: "File::write_all(bmp_screenshot)",
        })?;
    Ok(())
}
