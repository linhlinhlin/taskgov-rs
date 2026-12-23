//! Frameless Windows 11 HiDPI v2 GDI+ silent installer window for `TaskGovSetup.exe`.
//!
//! Renders a calm matte-obsidian or ceramic-paper rounded window with anti-aliased Wiii Lab ×
//! TaskGov `Neko Peek` cubic Bézier emblem, cached DPI-aware fonts, critically-damped spring
//! progress bar, safe `GWLP_USERDATA` teardown, and an offscreen `--screenshot <PATH>` BMP export.

use std::ffi::OsStr;
use std::fs::File;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GdiFlush, GetDC,
    InvalidateRect, ReleaseDC, SelectObject, SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER,
    DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FF_SWISS, HFONT,
    OUT_TT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDrawLine, GdipDrawPath, GdipFillPath, GdipSetSmoothingMode, GdiplusShutdown,
    GdiplusStartup, GdiplusStartupInput, GpBrush, GpGraphics, GpPath, GpPen, GpSolidFill,
    SmoothingModeHighQuality, UnitPixel,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, GetClientRect,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, IsIconic, IsWindow, KillTimer, LoadCursorW,
    MoveWindow, PostQuitMessage, RegisterClassW, SendMessageW, SetTimer, SetWindowLongPtrW,
    ShowWindow, TranslateMessage, UnregisterClassW, CS_DROPSHADOW, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, ICON_BIG, ICON_SMALL, IDC_ARROW, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE,
    SW_MINIMIZE, SW_SHOW, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_NCCALCSIZE,
    WM_NCLBUTTONDOWN, WM_PAINT, WM_SETICON, WM_TIMER, WNDCLASSW, WS_EX_APPWINDOW, WS_POPUP,
};

use crate::brand_gdip::{create_setup_hicon_gdip, draw_wiii_neko_mark_gdip};
use crate::i18n::{strings, SetupLocale, SetupTheme};
use crate::installer::{run_install_pipeline, SetupArgs, UiProgress};

unsafe fn detect_os_light_theme() -> bool {
    let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = to_wide("AppsUseLightTheme");
    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = RegGetValueW(
        HKEY_CURRENT_USER,
        subkey.as_ptr(),
        value.as_ptr(),
        RRF_RT_REG_DWORD,
        std::ptr::null_mut(),
        (&mut data as *mut u32).cast(),
        &mut size,
    );
    status == ERROR_SUCCESS && data == 1
}

unsafe fn detect_os_locale() -> SetupLocale {
    if (GetUserDefaultUILanguage() & 0x03FF) == 0x002A {
        SetupLocale::Vi
    } else {
        SetupLocale::En
    }
}

const LOGICAL_WIDTH: i32 = 468;
const LOGICAL_HEIGHT: i32 = 280;
const TIMER_ID: usize = 1;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;
const HTCAPTION: usize = 2;

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn scale(v: i32, dpi: u32) -> i32 {
    (v * dpi as i32 + 48) / 96
}

struct CachedFonts {
    dpi: u32,
    title: HFONT,
    subtitle: HFONT,
    caption: HFONT,
}

impl CachedFonts {
    unsafe fn new(dpi: u32) -> Self {
        Self {
            dpi,
            title: create_ui_font(scale(20, dpi), 600, "Segoe UI Variable Display"),
            subtitle: create_ui_font(scale(13, dpi), 400, "Segoe UI Variable Text"),
            caption: create_ui_font(scale(11, dpi), 500, "Segoe UI Variable Small"),
        }
    }

    unsafe fn ensure_dpi(&mut self, dpi: u32) {
        if self.dpi != dpi {
            self.release();
            self.dpi = dpi;
            self.title = create_ui_font(scale(20, dpi), 600, "Segoe UI Variable Display");
            self.subtitle = create_ui_font(scale(13, dpi), 400, "Segoe UI Variable Text");
            self.caption = create_ui_font(scale(11, dpi), 500, "Segoe UI Variable Small");
        }
    }

    unsafe fn release(&mut self) {
        if !self.title.is_null() {
            DeleteObject(self.title);
            self.title = std::ptr::null_mut();
        }
        if !self.subtitle.is_null() {
            DeleteObject(self.subtitle);
            self.subtitle = std::ptr::null_mut();
        }
        if !self.caption.is_null() {
            DeleteObject(self.caption);
            self.caption = std::ptr::null_mut();
        }
    }
}

impl Drop for CachedFonts {
    fn drop(&mut self) {
        unsafe {
            self.release();
        }
    }
}

struct WindowCtx {
    progress: Arc<Mutex<UiProgress>>,
    cancel: Arc<AtomicBool>,
    started: Instant,
    last_frame: Instant,
    displayed_pct: f32,
    displayed_vel: f32,
    hover_btn: u8,
    auto_close_at: Option<Instant>,
    fonts: CachedFonts,
    theme: SetupTheme,
}

fn hit_test_control(x: i32, y: i32, w: i32, dpi: u32) -> u8 {
    let top = scale(12, dpi);
    let btn_w = scale(30, dpi);
    let btn_h = scale(26, dpi);
    let right_pad = scale(12, dpi);
    let close_x0 = w - right_pad - btn_w;
    let min_x0 = close_x0 - btn_w - scale(4, dpi);
    if y >= top && y <= top + btn_h {
        if x >= close_x0 && x <= close_x0 + btn_w {
            return 2;
        }
        if x >= min_x0 && x <= min_x0 + btn_w {
            return 1;
        }
    }
    0
}

pub fn run_setup_window(args: SetupArgs) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let mut gdip_token: usize = 0;
        let startup = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        let gdip_ok = GdiplusStartup(&mut gdip_token, &startup, std::ptr::null_mut()) == 0;

        let locale = args.lang_override.unwrap_or_else(|| detect_os_locale());
        let is_light = args
            .theme_override
            .unwrap_or_else(|| detect_os_light_theme());
        let theme = SetupTheme::for_light(is_light);
        let t = strings(locale);

        if let Some(ref bmp_path) = args.screenshot {
            let snap = if args.preview_error {
                UiProgress {
                    title: t.error_title.into(),
                    subtitle: t.error_pipe_sub.into(),
                    target_percent: Some(0),
                    failed: true,
                    finished: false,
                }
            } else {
                UiProgress {
                    title: t.installing_title.into(),
                    subtitle: t.configuring_sub.into(),
                    target_percent: Some(68),
                    failed: false,
                    finished: false,
                }
            };
            let mut ctx = WindowCtx {
                progress: Arc::new(Mutex::new(snap)),
                cancel: Arc::new(AtomicBool::new(false)),
                started: Instant::now(),
                last_frame: Instant::now(),
                displayed_pct: if args.preview_error { 0.0 } else { 68.0 },
                displayed_vel: 0.0,
                hover_btn: 0,
                auto_close_at: None,
                fonts: CachedFonts::new(96),
                theme,
            };
            let _ = render_offscreen_bmp(bmp_path, 96, &mut ctx);
            drop(ctx);
            if gdip_ok {
                GdiplusShutdown(gdip_token);
            }
            return;
        }

        let hinstance = GetModuleHandleW(std::ptr::null());
        let class_name = to_wide("TaskGovSilentInstallerClass");
        let window_title = to_wide(t.window_title);
        let icon_big = if gdip_ok {
            create_setup_hicon_gdip(32)
        } else {
            std::ptr::null_mut()
        };
        let icon_small = if gdip_ok {
            create_setup_hicon_gdip(16)
        } else {
            std::ptr::null_mut()
        };

        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW | CS_DROPSHADOW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: icon_big,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let x = (screen_w - LOGICAL_WIDTH) / 2;
        let y = (screen_h - LOGICAL_HEIGHT) / 2;

        // Create hidden first so `GWLP_USERDATA` is bound BEFORE any `WM_PAINT` fires.
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name.as_ptr(),
            window_title.as_ptr(),
            WS_POPUP,
            x,
            y,
            LOGICAL_WIDTH,
            LOGICAL_HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            let _ = UnregisterClassW(class_name.as_ptr(), hinstance);
            if !icon_big.is_null() {
                DestroyIcon(icon_big);
            }
            if !icon_small.is_null() {
                DestroyIcon(icon_small);
            }
            if gdip_ok {
                GdiplusShutdown(gdip_token);
            }
            return;
        }
        if !icon_big.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, icon_big as LPARAM);
        }
        if !icon_small.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, icon_small as LPARAM);
        }

        let dpi = GetDpiForWindow(hwnd).max(96);
        let init_prog = UiProgress {
            title: t.preparing_title.into(),
            subtitle: t.preparing_sub.into(),
            target_percent: None,
            failed: false,
            finished: false,
        };
        let progress = Arc::new(Mutex::new(init_prog));
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_done = Arc::new(AtomicBool::new(false));

        let ctx = Box::new(WindowCtx {
            progress: Arc::clone(&progress),
            cancel: Arc::clone(&cancel),
            started: Instant::now(),
            last_frame: Instant::now(),
            displayed_pct: 0.0,
            displayed_vel: 0.0,
            hover_btn: 0,
            auto_close_at: None,
            fonts: CachedFonts::new(dpi),
            theme,
        });
        let ctx_ptr = Box::into_raw(ctx);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);

        // Spawn installer worker ONLY after window creation succeeds.
        let worker_progress = Arc::clone(&progress);
        let worker_cancel = Arc::clone(&cancel);
        let worker_done_flag = Arc::clone(&worker_done);
        std::thread::spawn(move || {
            run_install_pipeline(args, locale, worker_progress, worker_cancel);
            worker_done_flag.store(true, Ordering::Release);
        });

        let corner_pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner_pref as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );

        if dpi != 96 {
            let sw = scale(LOGICAL_WIDTH, dpi);
            let sh = scale(LOGICAL_HEIGHT, dpi);
            let sx = (screen_w - sw) / 2;
            let sy = (screen_h - sh) / 2;
            MoveWindow(hwnd, sx, sy, sw, sh, 1);
        }

        ShowWindow(hwnd, SW_SHOW);
        SetTimer(hwnd, TIMER_ID, 16, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Guarantee `hwnd` is hidden/destroyed and `WNDCLASSW` unregistered BEFORE destroying icons (`M4`).
        if IsWindow(hwnd) != 0 {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, 0);
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, 0);
            ShowWindow(hwnd, SW_HIDE);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DestroyWindow(hwnd);
        }
        let _ = UnregisterClassW(class_name.as_ptr(), hinstance);
        if !icon_big.is_null() {
            DestroyIcon(icon_big);
        }
        if !icon_small.is_null() {
            DestroyIcon(icon_small);
        }
        cancel.store(true, Ordering::Relaxed);
        let wait_deadline = Instant::now() + Duration::from_secs(5);
        while !worker_done.load(Ordering::Acquire) && Instant::now() < wait_deadline {
            std::thread::sleep(Duration::from_millis(25));
        }

        drop(Box::from_raw(ctx_ptr));
        if gdip_ok {
            GdiplusShutdown(gdip_token);
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowCtx;

    match msg {
        WM_NCCALCSIZE => 0,
        WM_ERASEBKGND => 1,
        WM_TIMER => {
            if !ptr.is_null() {
                let ctx = &mut *ptr;
                let (target, finished) = ctx
                    .progress
                    .lock()
                    .map(|g| (g.target_percent, g.finished))
                    .unwrap_or((None, false));

                let dt = ctx.last_frame.elapsed().as_secs_f32().clamp(0.001, 0.08);
                ctx.last_frame = Instant::now();
                if let Some(t) = target {
                    let tf = f32::from(t);
                    if tf > ctx.displayed_pct {
                        // Closed-form critically damped spring (`response = 0.28s`, zero overshoot)
                        let w0 = core::f32::consts::TAU / 0.28;
                        let y0 = ctx.displayed_pct - tf;
                        let v0 = ctx.displayed_vel;
                        let decay = (-w0 * dt).exp();
                        let c2 = v0 + w0 * y0;
                        let next_pos = (tf + decay * (y0 + c2 * dt)).clamp(ctx.displayed_pct, tf);
                        ctx.displayed_vel = (decay * (v0 - w0 * c2 * dt)).max(0.0);
                        ctx.displayed_pct = if (tf - next_pos) < 0.05 { tf } else { next_pos };
                    }
                }

                if finished {
                    let deadline = *ctx.auto_close_at.get_or_insert_with(Instant::now);
                    if deadline.elapsed().as_millis() >= 650 {
                        DestroyWindow(hwnd);
                        return 0;
                    }
                }
            }
            if IsIconic(hwnd) == 0 {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_MOUSEMOVE => {
            if !ptr.is_null() {
                let ctx = &mut *ptr;
                let x = (lparam & 0xffff) as i16 as i32;
                let y = ((lparam >> 16) & 0xffff) as i16 as i32;
                let mut rc: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut rc);
                let dpi = GetDpiForWindow(hwnd).max(96);
                let hit = hit_test_control(x, y, rc.right - rc.left, dpi);
                if hit != ctx.hover_btn {
                    ctx.hover_btn = hit;
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xffff) as i16 as i32;
            let y = ((lparam >> 16) & 0xffff) as i16 as i32;
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            let dpi = GetDpiForWindow(hwnd).max(96);
            match hit_test_control(x, y, rc.right - rc.left, dpi) {
                1 => {
                    ShowWindow(hwnd, SW_MINIMIZE);
                    0
                }
                2 => {
                    if !ptr.is_null() {
                        (*ptr).cancel.store(true, Ordering::Relaxed);
                    }
                    DestroyWindow(hwnd);
                    0
                }
                _ => {
                    ReleaseCapture();
                    SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION, 0);
                    0
                }
            }
        }
        WM_PAINT => {
            if ptr.is_null() {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            paint_window(hwnd, &mut *ptr);
            0
        }
        WM_DESTROY => {
            KillTimer(hwnd, TIMER_ID);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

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

unsafe fn paint_surface(
    mem_dc: windows_sys::Win32::Graphics::Gdi::HDC,
    w: i32,
    h: i32,
    dpi: u32,
    ctx: &mut WindowCtx,
) {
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

unsafe fn paint_window(hwnd: HWND, ctx: &mut WindowCtx) {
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

unsafe fn render_offscreen_bmp(path: &Path, dpi: u32, ctx: &mut WindowCtx) -> Result<(), String> {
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

unsafe fn create_ui_font(height: i32, weight: i32, family: &str) -> HFONT {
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
