//! GDI+ & ClearType surface painting, window controls, and offscreen 24-bit BMP export
//! for the frameless `TaskGovSetup.exe` window.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GdiFlush, GetDC,
    ReleaseDC, SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FF_SWISS, HDC, HFONT, OUT_TT_PRECIS,
    PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDrawLine, GdipDrawPath, GdipFillPath, GdipSetSmoothingMode, GpBrush,
    GpGraphics, GpPath, GpPen, GpSolidFill, SmoothingModeHighQuality, UnitPixel,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::brand_gdip::draw_wiii_neko_mark_gdip;
use crate::i18n::SetupTheme;
use crate::win_gui::{scale, to_wide, WindowCtx, LOGICAL_HEIGHT, LOGICAL_WIDTH};

unsafe fn build_rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
        return std::ptr::null_mut();
    }
    let d = (r * 2.0).min(w).min(h);
    if d <= 0.5 {
        GdipDeletePath(path);
        return std::ptr::null_mut();
    }
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);
    path
}

unsafe fn fill_rounded_rect(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: u32,
) {
    let path = build_rounded_rect_path(x, y, w, h, r);
    if path.is_null() {
        return;
    }
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(color, &mut brush) == 0 && !brush.is_null() {
        GdipFillPath(g, brush.cast::<GpBrush>(), path);
        GdipDeleteBrush(brush.cast::<GpBrush>());
    }
    GdipDeletePath(path);
}

unsafe fn draw_brand_mark_gdip(g: *mut GpGraphics, th: SetupTheme, x: f32, y: f32, sz: f32) {
    draw_wiii_neko_mark_gdip(g, th.is_light, x, y, sz, false);
}

unsafe fn paint_surface(mem_dc: HDC, w: i32, h: i32, dpi: u32, ctx: &mut WindowCtx) {
    ctx.fonts.ensure_dpi(dpi);
    let th = ctx.theme;
    let rc = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };

    let bg_brush = CreateSolidBrush(th.bg);
    if !bg_brush.is_null() {
        FillRect(mem_dc, &rc, bg_brush);
        DeleteObject(bg_brush);
    }

    let snap = ctx.progress.lock().map(|g| g.clone()).unwrap_or_default();

    let mut gdip_g: *mut GpGraphics = std::ptr::null_mut();
    if GdipCreateFromHDC(mem_dc, &mut gdip_g) == 0 && !gdip_g.is_null() {
        GdipSetSmoothingMode(gdip_g, SmoothingModeHighQuality);

        let border_path = build_rounded_rect_path(
            0.5,
            0.5,
            w as f32 - 1.0,
            h as f32 - 1.0,
            scale(10, dpi) as f32,
        );
        if !border_path.is_null() {
            let mut pen: *mut GpPen = std::ptr::null_mut();
            if GdipCreatePen1(th.border, 1.0, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                GdipDrawPath(gdip_g, pen, border_path);
                GdipDeletePen(pen);
            }
            GdipDeletePath(border_path);
        }

        draw_window_controls_gdip(gdip_g, th, w, dpi, ctx.hover_btn);

        let logo_sz = scale(56, dpi) as f32;
        draw_brand_mark_gdip(
            gdip_g,
            th,
            (w as f32 - logo_sz) / 2.0,
            scale(36, dpi) as f32,
            logo_sz,
        );

        let bar_w = scale(320, dpi) as f32;
        let bar_h = scale(4, dpi).max(4) as f32;
        let bar_x = (w as f32 - bar_w) / 2.0;
        let bar_y = scale(164, dpi) as f32;
        let bar_r = bar_h / 2.0;

        fill_rounded_rect(gdip_g, bar_x, bar_y, bar_w, bar_h, bar_r, th.track);

        if snap.failed {
            fill_rounded_rect(gdip_g, bar_x, bar_y, bar_w, bar_h, bar_r, th.signal);
        } else if snap.target_percent.is_some() {
            let pct = ctx.displayed_pct.clamp(0.0, 100.0);
            let fill_w = (bar_w * pct) / 100.0;
            if fill_w > 1.0 {
                fill_rounded_rect(
                    gdip_g,
                    bar_x,
                    bar_y,
                    fill_w.max(bar_h),
                    bar_h,
                    bar_r,
                    th.fill,
                );
            }
        } else {
            let elapsed = ctx.started.elapsed().as_secs_f32();
            let raw_t = (elapsed * 0.68) % 1.0;
            let cycle = raw_t * raw_t * (3.0 - 2.0 * raw_t);
            let seg_w = bar_w * 0.28;
            let travel = bar_w + seg_w;
            let pos = bar_x - seg_w + travel * cycle;
            let x0 = pos.max(bar_x);
            let x1 = (pos + seg_w).min(bar_x + bar_w);
            if x1 - x0 > 1.0 {
                fill_rounded_rect(
                    gdip_g,
                    x0,
                    bar_y,
                    (x1 - x0).max(bar_h),
                    bar_h,
                    bar_r,
                    th.fill,
                );
            }
        }

        GdipDeleteGraphics(gdip_g);
    }

    SetBkMode(mem_dc, TRANSPARENT as i32);
    let prev_font = SelectObject(mem_dc, ctx.fonts.title);
    SetTextColor(
        mem_dc,
        if snap.failed {
            th.signal_text
        } else {
            th.title_text
        },
    );
    let mut title_rc = RECT {
        left: scale(28, dpi),
        top: scale(106, dpi),
        right: w - scale(28, dpi),
        bottom: scale(146, dpi),
    };
    let title_w = to_wide(&snap.title);
    DrawTextW(
        mem_dc,
        title_w.as_ptr(),
        -1,
        &mut title_rc,
        DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    SelectObject(mem_dc, prev_font);

    if !snap.subtitle.is_empty() {
        let pf2 = SelectObject(mem_dc, ctx.fonts.subtitle);
        SetTextColor(
            mem_dc,
            if snap.failed {
                th.err_sub_text
            } else {
                th.sub_text
            },
        );
        let mut sub_rc = RECT {
            left: scale(36, dpi),
            top: scale(186, dpi),
            right: w - scale(36, dpi),
            bottom: h - scale(38, dpi),
        };
        let sub_w = to_wide(&snap.subtitle);
        DrawTextW(
            mem_dc,
            sub_w.as_ptr(),
            -1,
            &mut sub_rc,
            DT_CENTER | DT_WORDBREAK | DT_NOPREFIX,
        );
        SelectObject(mem_dc, pf2);
    }

    let pf3 = SelectObject(mem_dc, ctx.fonts.caption);
    SetTextColor(mem_dc, th.caption_text);
    let mut lab_rc = RECT {
        left: scale(24, dpi),
        top: h - scale(30, dpi),
        right: w - scale(24, dpi),
        bottom: h - scale(10, dpi),
    };
    let lab_w = to_wide("The Wiii Lab");
    DrawTextW(
        mem_dc,
        lab_w.as_ptr(),
        -1,
        &mut lab_rc,
        DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
    );
    SelectObject(mem_dc, pf3);
}

pub(crate) unsafe fn paint_window(hwnd: HWND, ctx: &mut WindowCtx) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    if hdc.is_null() {
        return;
    }
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w <= 0 || h <= 0 {
        EndPaint(hwnd, &ps);
        return;
    }
    let dpi = GetDpiForWindow(hwnd).max(96);

    let mem_dc = CreateCompatibleDC(hdc);
    if !mem_dc.is_null() {
        let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
        if !mem_bmp.is_null() {
            let old_bmp = SelectObject(mem_dc, mem_bmp);
            paint_surface(mem_dc, w, h, dpi, ctx);
            BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            DeleteObject(mem_bmp);
        }
        DeleteDC(mem_dc);
    }
    EndPaint(hwnd, &ps);
}

pub(crate) unsafe fn render_offscreen_bmp(
    path: &Path,
    dpi: u32,
    ctx: &mut WindowCtx,
) -> Result<(), String> {
    let w = scale(LOGICAL_WIDTH, dpi);
    let h = scale(LOGICAL_HEIGHT, dpi);
    let screen_dc = GetDC(std::ptr::null_mut());
    if screen_dc.is_null() {
        return Err("GetDC failed".into());
    }
    let mem_dc = CreateCompatibleDC(screen_dc);
    ReleaseDC(std::ptr::null_mut(), screen_dc);
    if mem_dc.is_null() {
        return Err("CreateCompatibleDC failed".into());
    }

    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 24;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let dib = CreateDIBSection(
        mem_dc,
        &bmi,
        DIB_RGB_COLORS,
        &mut bits_ptr,
        std::ptr::null_mut(),
        0,
    );
    if dib.is_null() || bits_ptr.is_null() {
        if !dib.is_null() {
            DeleteObject(dib);
        }
        DeleteDC(mem_dc);
        return Err("CreateDIBSection failed".into());
    }

    let old = SelectObject(mem_dc, dib);
    paint_surface(mem_dc, w, h, dpi, ctx);
    GdiFlush();

    let stride = ((w as usize * 3) + 3) & !3;
    let img_bytes = stride * (h as usize);
    let pixel_slice = std::slice::from_raw_parts(bits_ptr.cast::<u8>(), img_bytes);

    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(path)?;
        let file_size = 54u32 + img_bytes as u32;
        let mut hdr = [0u8; 54];
        hdr[0..2].copy_from_slice(b"BM");
        hdr[2..6].copy_from_slice(&file_size.to_le_bytes());
        hdr[10..14].copy_from_slice(&54u32.to_le_bytes());
        hdr[14..18].copy_from_slice(&40u32.to_le_bytes());
        hdr[18..22].copy_from_slice(&w.to_le_bytes());
        hdr[22..26].copy_from_slice(&h.to_le_bytes());
        hdr[26..28].copy_from_slice(&1u16.to_le_bytes());
        hdr[28..30].copy_from_slice(&24u16.to_le_bytes());
        hdr[34..38].copy_from_slice(&(img_bytes as u32).to_le_bytes());
        f.write_all(&hdr)?;
        f.write_all(pixel_slice)?;
        Ok(())
    })();

    SelectObject(mem_dc, old);
    DeleteObject(dib);
    DeleteDC(mem_dc);
    write_res.map_err(|e| e.to_string())
}

unsafe fn draw_window_controls_gdip(
    g: *mut GpGraphics,
    th: SetupTheme,
    w: i32,
    dpi: u32,
    hover: u8,
) {
    let top = scale(12, dpi) as f32;
    let btn_w = scale(30, dpi) as f32;
    let btn_h = scale(26, dpi) as f32;
    let right_pad = scale(12, dpi) as f32;
    let close_x0 = w as f32 - right_pad - btn_w;
    let min_x0 = close_x0 - btn_w - scale(4, dpi) as f32;
    let r = scale(6, dpi) as f32;

    if hover == 1 {
        fill_rounded_rect(g, min_x0, top, btn_w, btn_h, r, th.ctrl_hover);
    }
    if hover == 2 {
        fill_rounded_rect(g, close_x0, top, btn_w, btn_h, r, th.close_hover);
    }

    let stroke = (dpi as f32 / 96.0 * 1.4).max(1.2);
    let mut min_pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(th.ctrl_ink, stroke, UnitPixel, &mut min_pen) == 0 && !min_pen.is_null() {
        let my = top + btn_h / 2.0;
        let pad = scale(10, dpi) as f32;
        GdipDrawLine(g, min_pen, min_x0 + pad, my, min_x0 + btn_w - pad, my);
        GdipDeletePen(min_pen);
    }

    let close_col = if hover == 2 {
        th.close_hover_ink
    } else {
        th.ctrl_ink
    };
    let mut close_pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(close_col, stroke, UnitPixel, &mut close_pen) == 0 && !close_pen.is_null() {
        let cx = close_x0 + btn_w / 2.0;
        let cy = top + btn_h / 2.0;
        let d = scale(4, dpi) as f32;
        GdipDrawLine(g, close_pen, cx - d, cy - d, cx + d, cy + d);
        GdipDrawLine(g, close_pen, cx + d, cy - d, cx - d, cy + d);
        GdipDeletePen(close_pen);
    }
}

pub(crate) unsafe fn create_ui_font(height: i32, weight: i32, family: &str) -> HFONT {
    let face = to_wide(family);
    CreateFontW(
        -height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        u32::from(DEFAULT_CHARSET),
        u32::from(OUT_TT_PRECIS),
        0,
        u32::from(CLEARTYPE_QUALITY),
        (DEFAULT_PITCH | FF_SWISS) as u32,
        face.as_ptr(),
    )
}
