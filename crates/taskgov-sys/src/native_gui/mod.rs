//! Zero-leak native Win32 GDI double-buffered desktop window (`wtm gui`).
//!
//! All `unsafe` Win32/GDI calls and handle lifecycles (`HWND`, `HDC`, `HBITMAP`, `HFONT`,
//! `HBRUSH`, `HPEN`) are isolated inside this module behind strict RAII `Drop` guards so
//! `taskgov-cli` remains `#![forbid(unsafe_code)]` and runs 24/7 with zero GDI or kernel
//! handle leaks while staying well under the `< 35 MiB` combined `UI + Service` RSS budget.

mod gdi;

use core::mem::zeroed;
use core::ptr;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use windows_sys::Win32::Foundation::{
    GetLastError, COLORREF, ERROR_SUCCESS, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, GetDC, SelectObject, ValidateRect,
    FF_MODERN, FF_SWISS, FIXED_PITCH, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HGDIOBJ, SRCCOPY,
    VARIABLE_PITCH,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetWindowLongPtrW, LoadCursorW, PeekMessageW, RegisterClassExW, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, UnregisterClassW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWLP_USERDATA,
    IDC_ARROW, MSG, PM_REMOVE, SW_SHOW, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_QUIT, WNDCLASSEXW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use self::gdi::{
    create_gdi_font, paint_draw_ops, prewarm_font_set, write_dib_bmp, FontSet, OwnedBitmap,
    OwnedMemDc, SelectedGdiObj, WindowDc,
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
    Escape,
    Up,
    Down,
    Hover { x: i32, y: i32 },
    Click { x: i32, y: i32 },
    Wheel { delta: i16 },
    Repaint,
    CloseRequested,
}

/// Safe drawing command executed inside a flicker-free double-buffered Win32 GDI pass.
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
    events: Vec<GuiEvent>,
    closed: bool,
}

unsafe extern "system" fn native_gui_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WndState;
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let _ = ValidateRect(hwnd, ptr::null());
            if !state_ptr.is_null() {
                let st = &mut *state_ptr;
                if !st.events.contains(&GuiEvent::Repaint) {
                    st.events.push(GuiEvent::Repaint);
                }
            }
            0
        }
        WM_CLOSE => {
            if !state_ptr.is_null() {
                let st = &mut *state_ptr;
                st.closed = true;
                st.events.push(GuiEvent::CloseRequested);
            }
            0
        }
        WM_LBUTTONDOWN => {
            if !state_ptr.is_null() {
                let st = &mut *state_ptr;
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                st.events.push(GuiEvent::Click { x, y });
            }
            0
        }
        WM_MOUSEMOVE => {
            if !state_ptr.is_null() {
                let st = &mut *state_ptr;
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                // Coalesce consecutive hover events so rapid mouse movement never floods the queue.
                if let Some(GuiEvent::Hover {
                    x: prev_x,
                    y: prev_y,
                }) = st.events.last_mut()
                {
                    *prev_x = x;
                    *prev_y = y;
                } else {
                    st.events.push(GuiEvent::Hover { x, y });
                }
            }
            0
        }
        WM_MOUSEWHEEL => {
            if !state_ptr.is_null() {
                let st = &mut *state_ptr;
                let delta = ((wparam >> 16) & 0xFFFF) as i16;
                st.events.push(GuiEvent::Wheel { delta });
            }
            0
        }
        WM_KEYDOWN => {
            if !state_ptr.is_null() {
                let st = &mut *state_ptr;
                let vk = (wparam & 0xFFFF) as u32;
                match vk {
                    0x1B => st.events.push(GuiEvent::Escape),
                    0x20 => st.events.push(GuiEvent::KeyChar(' ')),
                    0x26 => st.events.push(GuiEvent::Up),
                    0x28 => st.events.push(GuiEvent::Down),
                    0x41..=0x5A => {
                        let ch = (vk as u8 as char).to_ascii_lowercase();
                        st.events.push(GuiEvent::KeyChar(ch));
                    }
                    0x30..=0x39 => {
                        st.events.push(GuiEvent::KeyChar(vk as u8 as char));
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

/// Owned native Win32 desktop window with double-buffered GDI rendering and deterministic RAII cleanup.
#[must_use = "NativeWindow destroys its HWND, fonts, and window class on Drop"]
pub struct NativeWindow {
    hwnd: HWND,
    hinstance: HINSTANCE,
    class_wide: Vec<u16>,
    state_ptr: *mut WndState,
    fonts: FontSet,
}

impl NativeWindow {
    /// Creates a native Win32 desktop window (`visible = false` creates a real offscreen `HWND`
    /// for headless GDI soak verification or BMP screenshot capture without popping up on screen).
    pub fn create(title: &str, width: i32, height: i32, visible: bool) -> SysResult<Self> {
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
        let seq = GUI_CLASS_SEQ.fetch_add(1, Ordering::Relaxed);
        let class_name = format!("TaskGovNativeGui_{}_{}", std::process::id(), seq);
        let class_wide = to_wide_nul(&class_name);
        let title_wide = to_wide_nul(title);

        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(native_gui_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: unsafe { LoadCursorW(ptr::null_mut(), IDC_ARROW) },
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_wide.as_ptr(),
            hIconSm: ptr::null_mut(),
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

        let state_ptr = Box::into_raw(Box::new(WndState {
            events: Vec::with_capacity(16),
            closed: false,
        }));
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            // Apply native Windows 11 dark titlebar & obsidian caption color (ignored safely on older builds).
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

        let ui_pitch = (VARIABLE_PITCH as u32) | (FF_SWISS as u32);
        let mono_pitch = (FIXED_PITCH as u32) | (FF_MODERN as u32);
        let fonts = FontSet {
            ui_small: create_gdi_font(-12, FW_NORMAL as i32, ui_pitch, "Segoe UI"),
            ui_small_bold: create_gdi_font(-12, FW_SEMIBOLD as i32, ui_pitch, "Segoe UI"),
            ui_body: create_gdi_font(-14, FW_NORMAL as i32, ui_pitch, "Segoe UI"),
            ui_bold: create_gdi_font(-14, FW_SEMIBOLD as i32, ui_pitch, "Segoe UI"),
            ui_title: create_gdi_font(-19, FW_SEMIBOLD as i32, ui_pitch, "Segoe UI"),
            ui_hero: create_gdi_font(-26, FW_BOLD as i32, ui_pitch, "Segoe UI"),
            mono_small: create_gdi_font(-12, FW_NORMAL as i32, mono_pitch, "Consolas"),
            mono_body: create_gdi_font(-13, FW_NORMAL as i32, mono_pitch, "Consolas"),
            mono_title: create_gdi_font(-20, FW_BOLD as i32, mono_pitch, "Consolas"),
        };
        // Pre-warm all cached fonts once so Windows GDI font realization happens before tick 0
        // rather than triggering a 1-time lazy +1 GDI cache entry mid-soak.
        prewarm_font_set(hwnd, &fonts);

        Ok(Self {
            hwnd,
            hinstance,
            class_wide,
            state_ptr,
            fonts,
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

    /// Shows the native window after initial DWM chrome and first frame are prepared.
    pub fn show(&self) {
        if !self.hwnd.is_null() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
            }
        }
    }

    /// Returns the live client area `(width, height)` in pixels.
    pub fn client_size(&self) -> (i32, i32) {
        let mut rc: RECT = unsafe { zeroed() };
        let ok = unsafe { GetClientRect(self.hwnd, &mut rc) };
        if ok == 0 {
            return (1260, 780);
        }
        ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1))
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
            let st = unsafe { &mut *self.state_ptr };
            core::mem::take(&mut st.events)
        } else {
            Vec::new()
        };
        if saw_quit {
            out.push(GuiEvent::CloseRequested);
        }
        out
    }

    /// Executes all `ops` onto an offscreen compatible bitmap and blits atomically to the window.
    pub fn render_ops(&self, ops: &[DrawOp]) -> SysResult<()> {
        self.render_internal(ops, None)
    }

    /// Renders `ops` onto the offscreen double-buffer, blits to the window, AND saves a pixel-exact
    /// 24-bit BMP snapshot to `path` for visual QA inspection.
    pub fn render_ops_to_bmp(&self, ops: &[DrawOp], path: &Path) -> SysResult<()> {
        self.render_internal(ops, Some(path))
    }

    fn render_internal(&self, ops: &[DrawOp], bmp_out: Option<&Path>) -> SysResult<()> {
        let (w, h) = self.client_size();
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

        let raw_mem_dc = unsafe { CreateCompatibleDC(win_dc.hdc) };
        if raw_mem_dc.is_null() {
            return Err(SysError::InvalidHandle {
                api: "CreateCompatibleDC",
            });
        }
        let mem_dc = OwnedMemDc(raw_mem_dc);

        let raw_bmp = unsafe { CreateCompatibleBitmap(win_dc.hdc, w, h) };
        if raw_bmp.is_null() {
            return Err(SysError::InvalidHandle {
                api: "CreateCompatibleBitmap",
            });
        }
        let bmp = OwnedBitmap(raw_bmp);
        let _bmp_sel = SelectedGdiObj {
            hdc: mem_dc.0,
            prev: unsafe { SelectObject(mem_dc.0, bmp.0 as HGDIOBJ) },
        };

        paint_draw_ops(mem_dc.0, &self.fonts, ops);

        unsafe {
            let _ = BitBlt(win_dc.hdc, 0, 0, w, h, mem_dc.0, 0, 0, SRCCOPY);
        }

        if let Some(path) = bmp_out {
            // Deselect `bmp` temporarily inside `write_dib_bmp`? `GetDIBits` requires bitmap NOT
            // selected into a DC per MSDN, so drop `_bmp_sel` cleanly first!
            drop(_bmp_sel);
            write_dib_bmp(win_dc.hdc, bmp.0, w, h, path)?;
        }
        Ok(())
    }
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
            NativeWindow::create("TaskGov-RS GDI DotMatrix Test", 800, 480, false).expect("win");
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
            DrawOp::Circle {
                cx: 40,
                cy: 40,
                r: 4,
                fill: Some(Rgb(240, 68, 56)),
                stroke: None,
            },
            DrawOp::Circle {
                cx: 60,
                cy: 40,
                r: 5,
                fill: None,
                stroke: Some(Rgb(240, 68, 56)),
            },
            DrawOp::Polyline {
                points: vec![(20, 120), (80, 70), (140, 95), (220, 45)],
                color: Rgb(235, 235, 240),
                width: 2,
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
