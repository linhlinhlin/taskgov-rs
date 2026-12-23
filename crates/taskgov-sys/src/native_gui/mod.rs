//! Zero-leak native Win32 atomic-pixel double-buffered desktop window (`wtm gui`).
//!
//! All `unsafe` Win32/GDI calls and handle lifecycles (`HWND`, `HDC`, `HBITMAP`, `HFONT`,
//! `HICON`) are isolated inside this module behind strict RAII `Drop` guards. A persistent
//! 32-bit `CreateDIBSection` backbuffer eliminates per-frame kernel bitmap churn while a
//! pure-Rust `#![forbid(unsafe_code)]` gamma-correct analytical SDF + 4×4 uniform SSAA cubic
//! Bézier rasterizer ([`aa`], [`brand_vec`]) renders crisp Per-Monitor DPI v2 vector UI at zero
//! extra DLL/RSS cost.

mod aa;
mod app_icons;
mod brand_vec;
mod gdi;

use core::cell::RefCell;
use core::mem::zeroed;
use core::ptr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use windows_sys::Win32::Foundation::{
    GetLastError, COLORREF, ERROR_SUCCESS, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{BitBlt, GdiFlush, GetDC, ValidateRect, SRCCOPY};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetWindowLongPtrW, LoadCursorW, PeekMessageW, RegisterClassExW, SendMessageW, SetCursor,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, UnregisterClassW, CS_HREDRAW,
    CS_VREDRAW, CW_USEDEFAULT, GWLP_USERDATA, HTCLIENT, ICON_BIG, ICON_SMALL, IDC_ARROW, IDC_HAND,
    MINMAXINFO, MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SW_SHOW, WM_CLOSE,
    WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_QUIT, WM_SETCURSOR, WM_SETICON, WNDCLASSEXW, WS_OVERLAPPEDWINDOW,
    WS_VISIBLE,
};

/// Win32 `WM_CHAR` (`0x0102`) for Unicode text input into live search controls.
const WM_CHAR: u32 = 0x0102;
/// Win32 `WM_MOUSELEAVE` (`0x02A3`, defined in `winuser.h` alongside `TrackMouseEvent`).
const WM_MOUSELEAVE: u32 = 0x02A3;

use self::app_icons::AppIconCache;
use self::gdi::{
    create_taskgov_hicon, paint_draw_ops_hybrid, prewarm_font_set, write_dib_bmp_from_backbuffer,
    BrandCache, FontSet, OwnedIcon, PersistentBackBuffer, WindowDc,
};
use crate::{SysError, SysResult};

static GUI_CLASS_SEQ: AtomicU64 = AtomicU64::new(1);

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

/// 24-bit sRGB color converted to Win32 `COLORREF` (`0x00BBGGRR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    #[inline]
    pub const fn to_colorref(self) -> COLORREF {
        (self.0 as u32) | ((self.1 as u32) << 8) | ((self.2 as u32) << 16)
    }
}

/// Typographic hierarchy scale backed by pre-allocated cached GDI fonts (zero per-frame allocs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontTier {
    Small,
    Body,
    Title,
    Hero,
}

/// High-level user input event emitted by [`NativeWindow::poll_events`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuiEvent {
    KeyChar(char),
    TextChar(char),
    Backspace,
    Escape,
    Up,
    Down,
    Hover { x: i32, y: i32 },
    HoverLeave,
    Click { x: i32, y: i32 },
    Wheel { delta: i16 },
    Repaint,
    CloseRequested,
}

/// Safe drawing command executed inside a flicker-free double-buffered atomic-pixel pass.
#[derive(Debug, Clone)]
pub enum DrawOp {
    FillRect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        color: Rgb,
    },
    StrokeRect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        color: Rgb,
    },
    RoundRect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        fill: Option<Rgb>,
        stroke: Option<Rgb>,
    },
    Circle {
        cx: i32,
        cy: i32,
        r: i32,
        fill: Option<Rgb>,
        stroke: Option<Rgb>,
    },
    CircleAa {
        cx: f32,
        cy: f32,
        r: f32,
        fill: Option<Rgb>,
        stroke: Option<Rgb>,
        stroke_w: f32,
    },
    Line {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        color: Rgb,
    },
    Polyline {
        points: Vec<(i32, i32)>,
        color: Rgb,
        width: i32,
    },
    PolylineAa {
        points: Vec<(f32, f32)>,
        color: Rgb,
        width: f32,
    },
    AreaFill {
        points: Vec<(i32, i32)>,
        baseline_y: i32,
        color: Rgb,
        top_alpha: u8,
    },
    BrandMark {
        x: i32,
        y: i32,
        size: i32,
        is_dark: bool,
        armed: bool,
        load_norm: f32,
        paused: bool,
    },
    AppIcon {
        x: i32,
        y: i32,
        size: i32,
        path: String,
        fallback_color: Rgb,
    },
    Text {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        text: String,
        color: Rgb,
        bold: bool,
        mono: bool,
        size: FontTier,
        align_right: bool,
        align_center: bool,
    },
}

struct WndState {
    events: RefCell<Vec<GuiEvent>>,
    closed: AtomicBool,
    dpi: AtomicU32,
    hand_cursor: AtomicBool,
    tracking_leave: AtomicBool,
}

#[inline]
fn to_logical_coord(phys: i32, dpi: u32) -> i32 {
    ((phys as f32) * 96.0 / (dpi.max(96) as f32)).round() as i32
}

#[inline]
fn to_logical_span_ceil(phys: i32, dpi: u32) -> i32 {
    ((phys as f32) * 96.0 / (dpi.max(96) as f32)).ceil() as i32
}

unsafe extern "system" fn native_gui_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WndState;
    match msg {
        WM_ERASEBKGND => 1,
        WM_GETMINMAXINFO => {
            let mmi = lparam as *mut MINMAXINFO;
            if !mmi.is_null() {
                let dpi = if !state_ptr.is_null() {
                    (*state_ptr).dpi.load(Ordering::Relaxed).max(96)
                } else {
                    96
                };
                (*mmi).ptMinTrackSize.x = ((920.0_f32 * dpi as f32) / 96.0).ceil() as i32;
                (*mmi).ptMinTrackSize.y = ((620.0_f32 * dpi as f32) / 96.0).ceil() as i32;
            }
            0
        }
        WM_PAINT => {
            let _ = ValidateRect(hwnd, ptr::null());
            if !state_ptr.is_null() {
                let mut evs = (*state_ptr).events.borrow_mut();
                if !evs.contains(&GuiEvent::Repaint) {
                    evs.push(GuiEvent::Repaint);
                }
            }
            0
        }
        WM_DPICHANGED => {
            // Update atomic DPI BEFORE `SetWindowPos` and hold ZERO borrows across the
            // synchronous re-entrant Win32 call (`B1` aliasing safety).
            let new_dpi = (wparam & 0xFFFF) as u32;
            if !state_ptr.is_null() && new_dpi >= 96 {
                (*state_ptr).dpi.store(new_dpi, Ordering::Relaxed);
            }
            let suggested = lparam as *const RECT;
            if !suggested.is_null() {
                let r = *suggested;
                let _ = SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    r.left,
                    r.top,
                    (r.right - r.left).max(320),
                    (r.bottom - r.top).max(240),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let post_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WndState;
            if !post_ptr.is_null() {
                let mut evs = (*post_ptr).events.borrow_mut();
                if !evs.contains(&GuiEvent::Repaint) {
                    evs.push(GuiEvent::Repaint);
                }
            }
            0
        }
        WM_SETCURSOR => {
            if (lparam & 0xFFFF) as u32 == HTCLIENT {
                let want_hand =
                    !state_ptr.is_null() && (*state_ptr).hand_cursor.load(Ordering::Relaxed);
                let res = if want_hand { IDC_HAND } else { IDC_ARROW };
                let _ = SetCursor(LoadCursorW(ptr::null_mut(), res));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CLOSE => {
            if !state_ptr.is_null() {
                let st = &*state_ptr;
                st.closed.store(true, Ordering::Relaxed);
                st.events.borrow_mut().push(GuiEvent::CloseRequested);
            }
            0
        }
        WM_LBUTTONDOWN => {
            if !state_ptr.is_null() {
                let st = &*state_ptr;
                let dpi = st.dpi.load(Ordering::Relaxed);
                let x = to_logical_coord((lparam & 0xFFFF) as i16 as i32, dpi);
                let y = to_logical_coord(((lparam >> 16) & 0xFFFF) as i16 as i32, dpi);
                st.events.borrow_mut().push(GuiEvent::Click { x, y });
            }
            0
        }
        WM_MOUSEMOVE => {
            if !state_ptr.is_null() {
                let st = &*state_ptr;
                if !st.tracking_leave.swap(true, Ordering::Relaxed) {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: core::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut tme) == 0 {
                        st.tracking_leave.store(false, Ordering::Relaxed);
                    }
                }
                let dpi = st.dpi.load(Ordering::Relaxed);
                let x = to_logical_coord((lparam & 0xFFFF) as i16 as i32, dpi);
                let y = to_logical_coord(((lparam >> 16) & 0xFFFF) as i16 as i32, dpi);
                let mut evs = st.events.borrow_mut();
                if let Some(GuiEvent::Hover {
                    x: prev_x,
                    y: prev_y,
                }) = evs.last_mut()
                {
                    *prev_x = x;
                    *prev_y = y;
                } else {
                    evs.push(GuiEvent::Hover { x, y });
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            if !state_ptr.is_null() {
                let st = &*state_ptr;
                st.tracking_leave.store(false, Ordering::Relaxed);
                st.hand_cursor.store(false, Ordering::Relaxed);
                st.events.borrow_mut().push(GuiEvent::HoverLeave);
            }
            0
        }
        WM_MOUSEWHEEL => {
            if !state_ptr.is_null() {
                let delta = ((wparam >> 16) & 0xFFFF) as i16;
                (*state_ptr)
                    .events
                    .borrow_mut()
                    .push(GuiEvent::Wheel { delta });
            }
            0
        }
        WM_CHAR => {
            if !state_ptr.is_null() {
                let code = (wparam & 0xFFFF) as u32;
                let mut evs = (*state_ptr).events.borrow_mut();
                if code == 0x08 {
                    evs.push(GuiEvent::Backspace);
                } else if code >= 0x20 && code != 0x7F {
                    if let Some(ch) = char::from_u32(code) {
                        evs.push(GuiEvent::TextChar(ch));
                    }
                }
            }
            0
        }
        WM_KEYDOWN => {
            if !state_ptr.is_null() {
                const VK_CONTROL: i32 = 0x11;
                const VK_MENU: i32 = 0x12;
                let ctrl_or_alt = (GetKeyState(VK_CONTROL) < 0) || (GetKeyState(VK_MENU) < 0);
                let mut evs = (*state_ptr).events.borrow_mut();
                let vk = (wparam & 0xFFFF) as u32;
                match vk {
                    0x0D if !ctrl_or_alt => evs.push(GuiEvent::KeyChar('\n')),
                    0x1B => evs.push(GuiEvent::Escape),
                    0x20 if !ctrl_or_alt => evs.push(GuiEvent::KeyChar(' ')),
                    0x26 => evs.push(GuiEvent::Up),
                    0x28 => evs.push(GuiEvent::Down),
                    0x41..=0x5A if !ctrl_or_alt => {
                        let ch = (vk as u8 as char).to_ascii_lowercase();
                        evs.push(GuiEvent::KeyChar(ch));
                    }
                    0x30..=0x39 if !ctrl_or_alt => {
                        evs.push(GuiEvent::KeyChar(vk as u8 as char));
                    }
                    _ => {}
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Returns the current process's live Win32 GDI object handle count (`GR_GDIOBJECTS`)
/// so soak tests can verify strictly zero GDI resource leaks.
pub fn current_gdi_object_count() -> u32 {
    unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) }
}

/// Returns `true` when Windows 10/11 user app theme preference (`AppsUseLightTheme`) is Light.
pub fn detect_windows_light_theme() -> bool {
    let subkey = to_wide_nul(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = to_wide_nul("AppsUseLightTheme");
    let mut data: u32 = 0;
    let mut size: u32 = core::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    status == ERROR_SUCCESS && data == 1
}

/// Returns `true` when the active Windows user UI language is Vietnamese (`LANG_VIETNAMESE = 0x2A`).
pub fn detect_windows_ui_vietnamese() -> bool {
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    (lang_id & 0x03FF) == 0x002A
}

struct RenderState {
    backbuffer: PersistentBackBuffer,
    fonts: FontSet,
    brands: BrandCache,
    app_icons: AppIconCache,
}

/// Owned native Win32 desktop window with persistent DIB AA compositing and RAII cleanup.
#[must_use = "NativeWindow destroys its HWND, DIB backbuffer, icons, fonts, and window class on Drop"]
pub struct NativeWindow {
    hwnd: HWND,
    hinstance: HINSTANCE,
    class_wide: Vec<u16>,
    state_ptr: *mut WndState,
    render: RefCell<RenderState>,
    _icon_big: Option<OwnedIcon>,
    _icon_small: Option<OwnedIcon>,
}

impl NativeWindow {
    /// Creates a native Win32 desktop window (`visible = false` creates a real offscreen `HWND`
    /// for headless soak verification or BMP screenshot capture without popping up on screen).
    pub fn create(title: &str, width: i32, height: i32, visible: bool) -> SysResult<Self> {
        // Opt into Per-Monitor DPI v2 so Windows 11 HiDPI displays never bitmap-blur the UI.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }

        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
        let seq = GUI_CLASS_SEQ.fetch_add(1, Ordering::Relaxed);
        let class_name = format!("TaskGovNativeGui_{}_{}", std::process::id(), seq);
        let class_wide = to_wide_nul(&class_name);
        let title_wide = to_wide_nul(title);

        let icon_big = create_taskgov_hicon(32);
        let icon_small = create_taskgov_hicon(16);

        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(native_gui_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: icon_big.as_ref().map_or(ptr::null_mut(), |i| i.0),
            hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_wide.as_ptr(),
            hIconSm: icon_small.as_ref().map_or(ptr::null_mut(), |i| i.0),
        };
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 {
            return Err(SysError::Win32 {
                api: "RegisterClassExW(NativeWindow)",
                code: unsafe { GetLastError() },
            });
        }

        let style = if visible {
            WS_OVERLAPPEDWINDOW | WS_VISIBLE
        } else {
            WS_OVERLAPPEDWINDOW
        };
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_wide.as_ptr(),
                title_wide.as_ptr(),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                width.max(320),
                height.max(240),
                ptr::null_mut(),
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            let code = unsafe { GetLastError() };
            unsafe {
                let _ = UnregisterClassW(class_wide.as_ptr(), hinstance);
            }
            return Err(SysError::Win32 {
                api: "CreateWindowExW(NativeWindow)",
                code,
            });
        }

        let mut live_dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let state_ptr = Box::into_raw(Box::new(WndState {
            events: RefCell::new(Vec::with_capacity(16)),
            closed: AtomicBool::new(false),
            dpi: AtomicU32::new(live_dpi),
            hand_cursor: AtomicBool::new(false),
            tracking_leave: AtomicBool::new(false),
        }));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        }
        if live_dpi > 96 {
            let scaled_w = ((width.max(320) as f32) * live_dpi as f32 / 96.0).round() as i32;
            let scaled_h = ((height.max(240) as f32) * live_dpi as f32 / 96.0).round() as i32;
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    0,
                    0,
                    scaled_w,
                    scaled_h,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE,
                );
            }
            live_dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
            unsafe {
                (*state_ptr).dpi.store(live_dpi, Ordering::Relaxed);
            }
        }
        unsafe {
            if let Some(ref ic) = icon_big {
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, ic.0 as LPARAM);
            }
            if let Some(ref ic) = icon_small {
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, ic.0 as LPARAM);
            }
            const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
            const DWMWA_CAPTION_COLOR: u32 = 35;
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark as *const i32).cast(),
                core::mem::size_of::<i32>() as u32,
            );
            let cap_color: COLORREF = Rgb(14, 14, 17).to_colorref();
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                (&cap_color as *const COLORREF).cast(),
                core::mem::size_of::<COLORREF>() as u32,
            );
            if visible {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
        }

        let raw_dc = unsafe { GetDC(hwnd) };
        if raw_dc.is_null() {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(hwnd);
                drop(Box::from_raw(state_ptr));
                let _ = UnregisterClassW(class_wide.as_ptr(), hinstance);
            }
            return Err(SysError::InvalidHandle {
                api: "GetDC(NativeWindow::create)",
            });
        }
        let win_dc = WindowDc { hwnd, hdc: raw_dc };
        let (pw, ph) = physical_client_size(hwnd);
        let backbuffer = match PersistentBackBuffer::create(win_dc.hdc, pw, ph) {
            Ok(bb) => bb,
            Err(err) => {
                drop(win_dc);
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let _ = DestroyWindow(hwnd);
                    drop(Box::from_raw(state_ptr));
                    let _ = UnregisterClassW(class_wide.as_ptr(), hinstance);
                }
                return Err(err);
            }
        };
        let fonts = FontSet::create_for_dpi(live_dpi);
        prewarm_font_set(&backbuffer, &fonts);

        Ok(Self {
            hwnd,
            hinstance,
            class_wide,
            state_ptr,
            render: RefCell::new(RenderState {
                backbuffer,
                fonts,
                brands: BrandCache::default(),
                app_icons: AppIconCache::default(),
            }),
            _icon_big: icon_big,
            _icon_small: icon_small,
        })
    }

    /// Updates Windows 11 DWM immersive dark/light titlebar and caption color dynamically.
    pub fn set_theme_chrome(&self, dark: bool, caption_rgb: Rgb) {
        if self.hwnd.is_null() {
            return;
        }
        unsafe {
            const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
            const DWMWA_CAPTION_COLOR: u32 = 35;
            let dark_val: i32 = i32::from(dark);
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark_val as *const i32).cast(),
                core::mem::size_of::<i32>() as u32,
            );
            let cap_color: COLORREF = caption_rgb.to_colorref();
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_CAPTION_COLOR,
                (&cap_color as *const COLORREF).cast(),
                core::mem::size_of::<COLORREF>() as u32,
            );
        }
    }

    /// Switches between pointer hand (`IDC_HAND`) and default arrow (`IDC_ARROW`) over interactive hitboxes.
    pub fn set_hand_cursor(&self, hand: bool) {
        if !self.state_ptr.is_null() {
            let prev = unsafe { (*self.state_ptr).hand_cursor.swap(hand, Ordering::Relaxed) };
            if prev != hand {
                let res = if hand { IDC_HAND } else { IDC_ARROW };
                unsafe {
                    let _ = SetCursor(LoadCursorW(ptr::null_mut(), res));
                }
            }
        }
    }

    /// Shows the native window after initial DWM chrome is configured.
    pub fn show(&self) {
        if !self.hwnd.is_null() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
            }
        }
    }

    /// Returns the live client area `(width, height)` in DPI-independent logical pixels
    /// (ceiling-rounded so root background fills cover 100% of physical pixels at fractional DPIs).
    pub fn client_size(&self) -> (i32, i32) {
        let (pw, ph) = physical_client_size(self.hwnd);
        let dpi = self.current_dpi();
        (
            to_logical_span_ceil(pw, dpi).max(1),
            to_logical_span_ceil(ph, dpi).max(1),
        )
    }

    fn current_dpi(&self) -> u32 {
        if !self.state_ptr.is_null() {
            unsafe { (*self.state_ptr).dpi.load(Ordering::Relaxed).max(96) }
        } else {
            96
        }
    }

    /// Pumps all queued Win32 messages without blocking and returns captured keyboard/mouse events.
    pub fn poll_events(&mut self) -> Vec<GuiEvent> {
        let mut msg: MSG = unsafe { zeroed() };
        let mut saw_quit = false;
        unsafe {
            while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    saw_quit = true;
                    break;
                }
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }
        let mut out = if !self.state_ptr.is_null() {
            let st = unsafe { &*self.state_ptr };
            core::mem::take(&mut *st.events.borrow_mut())
        } else {
            Vec::new()
        };
        if saw_quit {
            out.push(GuiEvent::CloseRequested);
        }
        out
    }

    /// Executes all `ops` onto the persistent 32-bit DIB and blits atomically to the window.
    pub fn render_ops(&self, ops: &[DrawOp]) -> SysResult<()> {
        self.render_internal(ops, None)
    }

    /// Renders `ops` onto the persistent DIB, blits to the window, AND writes a 24-bit BMP snapshot.
    pub fn render_ops_to_bmp(&self, ops: &[DrawOp], path: &Path) -> SysResult<()> {
        self.render_internal(ops, Some(path))
    }

    fn render_internal(&self, ops: &[DrawOp], bmp_out: Option<&Path>) -> SysResult<()> {
        let (pw, ph) = physical_client_size(self.hwnd);
        let dpi = self.current_dpi();
        let raw_dc = unsafe { GetDC(self.hwnd) };
        if raw_dc.is_null() {
            return Err(SysError::InvalidHandle {
                api: "GetDC(NativeWindow)",
            });
        }
        let win_dc = WindowDc {
            hwnd: self.hwnd,
            hdc: raw_dc,
        };

        let mut st = self.render.borrow_mut();
        st.backbuffer.ensure_size(pw, ph)?;
        if st.fonts.dpi != dpi {
            st.fonts = FontSet::create_for_dpi(dpi);
            prewarm_font_set(&st.backbuffer, &st.fonts);
        }

        let RenderState {
            ref mut backbuffer,
            ref fonts,
            ref mut brands,
            ref mut app_icons,
        } = *st;
        paint_draw_ops_hybrid(backbuffer, fonts, brands, app_icons, dpi, ops);

        unsafe {
            let _ = BitBlt(win_dc.hdc, 0, 0, pw, ph, backbuffer.mem_dc.0, 0, 0, SRCCOPY);
            // Synchronize GDI command batch so `BitBlt` finishes reading the persistent
            // DIBSection BEFORE the next frame's CPU software rasterizer writes to it (`M1`).
            let _ = GdiFlush();
        }

        if let Some(path) = bmp_out {
            write_dib_bmp_from_backbuffer(backbuffer, path)?;
        }
        Ok(())
    }
}

fn physical_client_size(hwnd: HWND) -> (i32, i32) {
    let mut rc: RECT = unsafe { zeroed() };
    let ok = unsafe { GetClientRect(hwnd, &mut rc) };
    if ok == 0 {
        return (1260, 780);
    }
    ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1))
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                // Detach state pointer BEFORE DestroyWindow so WM_DESTROY never touches freed memory.
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = ptr::null_mut();
        }
        if !self.state_ptr.is_null() {
            unsafe {
                drop(Box::from_raw(self.state_ptr));
            }
            self.state_ptr = ptr::null_mut();
        }
        unsafe {
            let _ = UnregisterClassW(self.class_wide.as_ptr(), self.hinstance);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{current_gdi_object_count, DrawOp, FontTier, NativeWindow, Rgb};

    #[test]
    fn native_gdi_window_renders_dotmatrix_primitives_with_zero_gdi_leak() {
        let _lock = crate::GDI_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut win =
            NativeWindow::create("TaskGov-RS Atomic-Pixel DIB Test", 800, 480, false).expect("win");
        let ops = vec![
            DrawOp::FillRect {
                x: 0,
                y: 0,
                w: 800,
                h: 480,
                color: Rgb(11, 11, 13),
            },
            DrawOp::RoundRect {
                x: 12,
                y: 12,
                w: 240,
                h: 140,
                radius: 12,
                fill: Some(Rgb(20, 20, 23)),
                stroke: Some(Rgb(38, 38, 44)),
            },
            DrawOp::BrandMark {
                x: 20,
                y: 20,
                size: 32,
                is_dark: true,
                armed: true,
                load_norm: 0.42,
                paused: false,
            },
            DrawOp::CircleAa {
                cx: 60.0,
                cy: 40.0,
                r: 5.0,
                fill: None,
                stroke: Some(Rgb(240, 68, 56)),
                stroke_w: 1.4,
            },
            DrawOp::AreaFill {
                points: vec![(20, 120), (80, 70), (140, 95), (220, 45)],
                baseline_y: 140,
                color: Rgb(232, 91, 63),
                top_alpha: 42,
            },
            DrawOp::PolylineAa {
                points: vec![(20.0, 120.0), (80.0, 70.0), (140.0, 95.0), (220.0, 45.0)],
                color: Rgb(235, 235, 240),
                width: 1.8,
            },
            DrawOp::Text {
                x: 24,
                y: 22,
                w: 180,
                h: 20,
                text: "01 CPU LOAD".into(),
                color: Rgb(176, 176, 186),
                bold: true,
                mono: true,
                size: FontTier::Small,
                align_right: false,
                align_center: false,
            },
        ];

        win.render_ops(&ops).expect("warmup 1");
        win.render_ops(&ops).expect("warmup 2");
        let gdi_before = current_gdi_object_count();
        for _ in 0..20 {
            let _ = win.poll_events();
            win.render_ops(&ops).expect("render frame");
        }
        let gdi_after = current_gdi_object_count();
        assert_eq!(
            gdi_before, gdi_after,
            "NativeWindow::render_ops leaked GDI objects ({gdi_before} -> {gdi_after})"
        );

        let bmp_path =
            std::env::temp_dir().join(format!("taskgov_gdi_unit_{}.bmp", std::process::id()));
        win.render_ops_to_bmp(&ops, &bmp_path).expect("bmp export");
        let bytes = std::fs::read(&bmp_path).expect("read bmp");
        let _ = std::fs::remove_file(&bmp_path);
        assert!(bytes.len() > 54 && &bytes[0..2] == b"BM");
        assert_eq!(gdi_before, current_gdi_object_count());
    }
}
