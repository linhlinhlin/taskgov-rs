//! GDI+ anti-aliased cubic Bézier renderer for The Wiii Lab × TaskGov `Neko Peek` brand mark
//! and native 32-bit premultiplied-alpha Win32 taskbar `HICON` generation (`TaskGovSetup.exe`).

use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipAddPathBezier, GdipClosePathFigure,
    GdipCreateBitmapFromScan0, GdipCreatePath, GdipCreatePen1, GdipCreateSolidFill,
    GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDisposeImage,
    GdipDrawArc, GdipDrawPath, GdipFillEllipse, GdipFillPath, GdipGetImageGraphicsContext,
    GdipSetPenEndCap, GdipSetPenStartCap, GdipSetSmoothingMode, GpBitmap, GpBrush, GpGraphics,
    GpImage, GpPath, GpPen, GpSolidFill, LineCapRound, SmoothingModeHighQuality, UnitPixel,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

/// GDI+ `PixelFormat32bppPARGB` (`0x000E200B`) for premultiplied 32-bit alpha DIB rendering.
const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;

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

const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

unsafe fn fill_cubic_path(
    g: *mut GpGraphics,
    segs: &[CubicSeg],
    ox: f32,
    oy: f32,
    sc: f32,
    fill_argb: u32,
    stroke_argb: Option<(u32, f32)>,
) {
    let mut path: *mut GpPath = std::ptr::null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
        return;
    }
    for &(p0, p1, p2, p3) in segs {
        GdipAddPathBezier(
            path,
            ox + p0.0 * sc,
            oy + p0.1 * sc,
            ox + p1.0 * sc,
            oy + p1.1 * sc,
            ox + p2.0 * sc,
            oy + p2.1 * sc,
            ox + p3.0 * sc,
            oy + p3.1 * sc,
        );
    }
    GdipClosePathFigure(path);

    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(fill_argb, &mut brush) == 0 && !brush.is_null() {
        GdipFillPath(g, brush.cast::<GpBrush>(), path);
        GdipDeleteBrush(brush.cast::<GpBrush>());
    }
    if let Some((scol, sw)) = stroke_argb {
        let mut pen: *mut GpPen = std::ptr::null_mut();
        if GdipCreatePen1(scol, sw, UnitPixel, &mut pen) == 0 && !pen.is_null() {
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
    }
    GdipDeletePath(path);
}

unsafe fn fill_ellipse_solid(g: *mut GpGraphics, cx: f32, cy: f32, rx: f32, ry: f32, col: u32) {
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    if GdipCreateSolidFill(col, &mut brush) == 0 && !brush.is_null() {
        GdipFillEllipse(
            g,
            brush.cast::<GpBrush>(),
            cx - rx,
            cy - ry,
            rx * 2.0,
            ry * 2.0,
        );
        GdipDeleteBrush(brush.cast::<GpBrush>());
    }
}

/// Renders the canonical Wiii Lab × TaskGov `Neko Peek` cubic Bézier mark onto `g`.
pub unsafe fn draw_wiii_neko_mark_gdip(
    g: *mut GpGraphics,
    is_light: bool,
    x: f32,
    y: f32,
    sz: f32,
    with_tile: bool,
) {
    let s = sz / 256.0;
    if with_tile {
        let mut tile_path: *mut GpPath = std::ptr::null_mut();
        if GdipCreatePath(FillModeAlternate, &mut tile_path) == 0 && !tile_path.is_null() {
            let tx = x + 8.0 * s;
            let ty = y + 8.0 * s;
            let tw = 240.0 * s;
            let th = 240.0 * s;
            let d = 108.0 * s;
            GdipAddPathArc(tile_path, tx, ty, d, d, 180.0, 90.0);
            GdipAddPathArc(tile_path, tx + tw - d, ty, d, d, 270.0, 90.0);
            GdipAddPathArc(tile_path, tx + tw - d, ty + th - d, d, d, 0.0, 90.0);
            GdipAddPathArc(tile_path, tx, ty + th - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(tile_path);
            let mut br: *mut GpSolidFill = std::ptr::null_mut();
            if GdipCreateSolidFill(argb(255, 23, 24, 28), &mut br) == 0 && !br.is_null() {
                GdipFillPath(g, br.cast::<GpBrush>(), tile_path);
                GdipDeleteBrush(br.cast::<GpBrush>());
            }
            let mut rim: *mut GpPen = std::ptr::null_mut();
            if GdipCreatePen1(
                argb(28, 255, 255, 255),
                (3.0 * s).max(1.0),
                UnitPixel,
                &mut rim,
            ) == 0
                && !rim.is_null()
            {
                GdipDrawPath(g, rim, tile_path);
                GdipDeletePen(rim);
            }
            GdipDeletePath(tile_path);
        }
    }

    let (ntx, nty, nsc, arc_cx, arc_cy, arc_r, node_r) = if with_tile {
        (26.0, 58.0, 0.68, 115.5, 147.5, 100.0, 14.0)
    } else {
        (10.0, 48.0, 0.76, 110.0, 148.0, 112.0, 14.5)
    };
    let use_dark = !is_light || with_tile;
    let col_back = if use_dark {
        argb(255, 102, 99, 99)
    } else {
        argb(255, 42, 41, 40)
    };
    let col_front = if use_dark {
        argb(255, 133, 128, 128)
    } else {
        argb(255, 69, 66, 65)
    };
    let col_head = argb(255, 245, 240, 230);
    let col_eye = argb(255, 42, 41, 40);
    let col_arc = if use_dark {
        argb(255, 232, 91, 63)
    } else {
        argb(255, 214, 66, 39)
    };

    let ox = x + ntx * s;
    let oy = y + nty * s;
    let sc = nsc * s;

    fill_cubic_path(g, NEKO_TAIL_BACK, ox, oy, sc, col_back, None);
    let head_stroke = if !use_dark {
        Some((argb(46, 42, 41, 40), (3.6 * sc).max(0.9)))
    } else {
        None
    };
    fill_cubic_path(g, NEKO_HEAD, ox, oy, sc, col_head, head_stroke);
    fill_cubic_path(g, NEKO_TAIL_FRONT, ox, oy, sc, col_front, None);

    fill_ellipse_solid(
        g,
        ox + 111.0 * sc,
        oy + 103.0 * sc,
        10.0 * sc,
        15.0 * sc,
        col_eye,
    );
    fill_ellipse_solid(
        g,
        ox + 157.0 * sc,
        oy + 100.0 * sc,
        10.0 * sc,
        15.0 * sc,
        col_eye,
    );

    let acx = x + arc_cx * s;
    let acy = y + arc_cy * s;
    let ar = arc_r * s;
    let arc_w = (10.0 * s).max(1.5);
    let mut arc_pen: *mut GpPen = std::ptr::null_mut();
    if GdipCreatePen1(col_arc, arc_w, UnitPixel, &mut arc_pen) == 0 && !arc_pen.is_null() {
        GdipSetPenStartCap(arc_pen, LineCapRound);
        GdipSetPenEndCap(arc_pen, LineCapRound);
        GdipDrawArc(
            g,
            arc_pen,
            acx - ar,
            acy - ar,
            ar * 2.0,
            ar * 2.0,
            -76.0,
            78.0,
        );
        GdipDeletePen(arc_pen);
    }

    // Canonical BRAND.md equilibrium node angle (-38°).
    let ang = (-38.0_f32).to_radians();
    let nx = acx + ar * ang.cos();
    let ny = acy + ar * ang.sin();
    let nr = (node_r * s).max(1.8);
    fill_ellipse_solid(g, nx, ny, nr, nr, col_arc);
}

/// Renders a crisp 32-bit `PixelFormat32bppPARGB` Win32 `HICON` directly over a top-down DIB
/// scanline buffer with an explicitly initialized WORD-aligned 1-bpp AND-mask (`M3`).
pub unsafe fn create_setup_hicon_gdip(size: i32) -> HICON {
    let sz = size.clamp(16, 64);
    let screen_dc = GetDC(std::ptr::null_mut());
    if screen_dc.is_null() {
        return std::ptr::null_mut();
    }

    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = sz;
    bmi.bmiHeader.biHeight = -sz;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let color_bmp = CreateDIBSection(
        screen_dc,
        &bmi,
        DIB_RGB_COLORS,
        &mut bits_ptr,
        std::ptr::null_mut(),
        0,
    );
    ReleaseDC(std::ptr::null_mut(), screen_dc);
    if color_bmp.is_null() || bits_ptr.is_null() {
        if !color_bmp.is_null() {
            DeleteObject(color_bmp);
        }
        return std::ptr::null_mut();
    }

    let sz_u = sz as usize;
    std::ptr::write_bytes(bits_ptr.cast::<u8>(), 0, sz_u * sz_u * 4);

    // Wrap the DIB pixels as `PixelFormat32bppPARGB` so GDI+ writes true premultiplied alpha.
    let mut gp_bmp: *mut GpBitmap = std::ptr::null_mut();
    if GdipCreateBitmapFromScan0(
        sz,
        sz,
        sz * 4,
        PIXEL_FORMAT_32BPP_PARGB,
        bits_ptr.cast::<u8>(),
        &mut gp_bmp,
    ) != 0
        || gp_bmp.is_null()
    {
        DeleteObject(color_bmp);
        return std::ptr::null_mut();
    }

    let mut g: *mut GpGraphics = std::ptr::null_mut();
    if GdipGetImageGraphicsContext(gp_bmp.cast::<GpImage>(), &mut g) != 0 || g.is_null() {
        GdipDisposeImage(gp_bmp.cast::<GpImage>());
        DeleteObject(color_bmp);
        return std::ptr::null_mut();
    }

    GdipSetSmoothingMode(g, SmoothingModeHighQuality);
    draw_wiii_neko_mark_gdip(g, false, 0.0, 0.0, sz as f32, true);
    GdipDeleteGraphics(g);
    GdipDisposeImage(gp_bmp.cast::<GpImage>());

    // Build explicitly initialized WORD-aligned 1-bpp AND-mask derived from rendered alpha.
    let pixels = std::slice::from_raw_parts(bits_ptr.cast::<u32>(), sz_u * sz_u);
    let mask_stride = sz_u.div_ceil(16) * 2;
    let mut mask_bits = vec![0u8; mask_stride * sz_u];
    for y in 0..sz_u {
        for x in 0..sz_u {
            if ((pixels[y * sz_u + x] >> 24) & 0xFF) == 0 {
                mask_bits[y * mask_stride + (x / 8)] |= 0x80 >> (x % 8);
            }
        }
    }

    let mask_bmp = CreateBitmap(sz, sz, 1, 1, mask_bits.as_ptr().cast());
    let icon = if !mask_bmp.is_null() {
        let info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let h = CreateIconIndirect(&info);
        DeleteObject(mask_bmp);
        h
    } else {
        std::ptr::null_mut()
    };
    DeleteObject(color_bmp);
    icon
}
