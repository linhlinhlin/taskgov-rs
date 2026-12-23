//! Frameless Windows 11 HiDPI v2 GDI+ silent installer window for `TaskGovSetup.exe`.
//!
//! Renders a calm matte-obsidian or ceramic-paper rounded window with anti-aliased Wiii Lab ×
//! TaskGov `Neko Peek` cubic Bézier emblem, cached DPI-aware fonts, critically-damped spring
//! progress bar, safe `GWLP_USERDATA` teardown, and an offscreen `--screenshot <PATH>` BMP export.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{DeleteObject, InvalidateRect, HFONT};
use windows_sys::Win32::Graphics::GdiPlus::{GdiplusShutdown, GdiplusStartup, GdiplusStartupInput};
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

use crate::brand_gdip::create_setup_hicon_gdip;
use crate::i18n::{strings, SetupLocale, SetupTheme};
use crate::installer::{run_install_pipeline, SetupArgs, UiProgress};
use crate::win_paint::{create_ui_font, paint_window, render_offscreen_bmp};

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

pub(crate) const LOGICAL_WIDTH: i32 = 468;
pub(crate) const LOGICAL_HEIGHT: i32 = 280;
const TIMER_ID: usize = 1;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWCP_ROUND: u32 = 2;
const HTCAPTION: usize = 2;

pub(crate) fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub(crate) fn scale(v: i32, dpi: u32) -> i32 {
    (v * dpi as i32 + 48) / 96
}

pub(crate) struct CachedFonts {
    dpi: u32,
    pub(crate) title: HFONT,
    pub(crate) subtitle: HFONT,
    pub(crate) caption: HFONT,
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

    pub(crate) unsafe fn ensure_dpi(&mut self, dpi: u32) {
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

pub(crate) struct WindowCtx {
    pub(crate) progress: Arc<Mutex<UiProgress>>,
    cancel: Arc<AtomicBool>,
    pub(crate) started: Instant,
    last_frame: Instant,
    pub(crate) displayed_pct: f32,
    displayed_vel: f32,
    pub(crate) hover_btn: u8,
    auto_close_at: Option<Instant>,
    pub(crate) fonts: CachedFonts,
    pub(crate) theme: SetupTheme,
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
