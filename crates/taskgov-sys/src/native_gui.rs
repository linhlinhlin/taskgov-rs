//! Zero-leak native Win32 GDI double-buffered desktop window (`wtm gui`).
//!
//! All `unsafe` Win32/GDI calls and handle lifecycles (`HWND`, `HDC`, `HBITMAP`, `HFONT`,
//! `HBRUSH`, `HPEN`) are isolated inside this module behind strict RAII `Drop` guards so
//! `taskgov-cli` remains `#![forbid(unsafe_code)]` and runs 24/7 with zero GDI or kernel
//! handle leaks while staying well under the `< 35 MiB` combined `UI + Service` RSS budget.

use core::mem::zeroed;
use core::ptr;
use std::sync::atomic::{AtomicU64, Ordering};

use windows_sys::Win32::Foundation::{
    GetLastError, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, FillRect, GetDC, LineTo, MoveToEx, Polyline, ReleaseDC,
    SelectObject, SetBkMode, SetTextColor, ValidateRect, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FF_MODERN, FF_SWISS,
    FIXED_PITCH, FW_BOLD, FW_NORMAL, HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, HPEN,
    OUT_DEFAULT_PRECIS, PS_SOLID, SRCCOPY, TRANSPARENT, VARIABLE_PITCH,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetWindowLongPtrW, LoadCursorW, PeekMessageW, RegisterClassExW, SetWindowLongPtrW, ShowWindow,
    TranslateMessage, UnregisterClassW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWLP_USERDATA,
    IDC_ARROW, MSG, PM_REMOVE, SW_SHOW, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_PAINT, WM_QUIT,
    WNDCLASSEXW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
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

/// High-level user input event emitted by [`NativeWindow::poll_events`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuiEvent {
    KeyChar(char),
    Escape,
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
    },
}

struct WndState {
    events: Vec<GuiEvent>,
    closed: bool,
}

struct OwnedBrush(HBRUSH);
impl Drop for OwnedBrush {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }
}

struct OwnedPen(HPEN);
impl Drop for OwnedPen {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }
}

struct OwnedFont(HFONT);
impl Drop for OwnedFont {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }
}

struct OwnedBitmap(HBITMAP);
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }
}

struct OwnedMemDc(HDC);
impl Drop for OwnedMemDc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct WindowDc {
    hwnd: HWND,
    hdc: HDC,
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
struct SelectedGdiObj {
    hdc: HDC,
    prev: HGDIOBJ,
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
        WM_KEYDOWN => {
            if !state_ptr.is_null() {
                let st = &mut *state_ptr;
                let vk = (wparam & 0xFFFF) as u32;
                match vk {
                    0x1B => st.events.push(GuiEvent::Escape),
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

fn create_gdi_font(height: i32, weight: i32, pitch_family: u32, face: &str) -> OwnedFont {
    let wide = to_wide_nul(face);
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

/// Returns the current process's live Win32 GDI object handle count (`GR_GDIOBJECTS`)
/// so soak tests can verify strictly zero GDI resource leaks.
pub fn current_gdi_object_count() -> u32 {
    unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) }
}

/// Owned native Win32 desktop window with double-buffered GDI rendering and deterministic RAII cleanup.
#[must_use = "NativeWindow destroys its HWND, fonts, and window class on Drop"]
pub struct NativeWindow {
    hwnd: HWND,
    hinstance: HINSTANCE,
    class_wide: Vec<u16>,
    state_ptr: *mut WndState,
    font_ui: OwnedFont,
    font_ui_bold: OwnedFont,
    font_mono: OwnedFont,
}

impl NativeWindow {
    /// Creates a native Win32 desktop window (`visible = false` creates a real offscreen `HWND`
    /// for headless GDI soak verification without popping up on screen).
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
            if visible {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
        }

        let font_ui = create_gdi_font(
            -14,
            FW_NORMAL as i32,
            (VARIABLE_PITCH as u32) | (FF_SWISS as u32),
            "Segoe UI",
        );
        let font_ui_bold = create_gdi_font(
            -14,
            FW_BOLD as i32,
            (VARIABLE_PITCH as u32) | (FF_SWISS as u32),
            "Segoe UI",
        );
        let font_mono = create_gdi_font(
            -13,
            FW_NORMAL as i32,
            (FIXED_PITCH as u32) | (FF_MODERN as u32),
            "Consolas",
        );

        Ok(Self {
            hwnd,
            hinstance,
            class_wide,
            state_ptr,
            font_ui,
            font_ui_bold,
            font_mono,
        })
    }

    /// Returns the live client area `(width, height)` in pixels.
    pub fn client_size(&self) -> (i32, i32) {
        let mut rc: RECT = unsafe { zeroed() };
        let ok = unsafe { GetClientRect(self.hwnd, &mut rc) };
        if ok == 0 {
            return (1160, 720);
        }
        ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1))
    }

    /// Pumps all queued Win32 messages without blocking and returns captured keyboard/close events.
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
        unsafe {
            SetBkMode(mem_dc.0, TRANSPARENT as i32);
        }

        for op in ops {
            match op {
                DrawOp::FillRect { x, y, w, h, color } => {
                    let br = OwnedBrush(unsafe { CreateSolidBrush(color.to_colorref()) });
                    if !br.0.is_null() {
                        let rc = RECT {
                            left: *x,
                            top: *y,
                            right: x.saturating_add(*w),
                            bottom: y.saturating_add(*h),
                        };
                        unsafe {
                            let _ = FillRect(mem_dc.0, &rc, br.0);
                        }
                    }
                }
                DrawOp::StrokeRect { x, y, w, h, color } => {
                    let pen = OwnedPen(unsafe { CreatePen(PS_SOLID, 1, color.to_colorref()) });
                    if !pen.0.is_null() {
                        let _pen_sel = SelectedGdiObj {
                            hdc: mem_dc.0,
                            prev: unsafe { SelectObject(mem_dc.0, pen.0 as HGDIOBJ) },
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
                            let _ = Polyline(mem_dc.0, pts.as_ptr(), pts.len() as i32);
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
                    let pen = OwnedPen(unsafe { CreatePen(PS_SOLID, 1, color.to_colorref()) });
                    if !pen.0.is_null() {
                        let _pen_sel = SelectedGdiObj {
                            hdc: mem_dc.0,
                            prev: unsafe { SelectObject(mem_dc.0, pen.0 as HGDIOBJ) },
                        };
                        unsafe {
                            let _ = MoveToEx(mem_dc.0, *x1, *y1, ptr::null_mut());
                            let _ = LineTo(mem_dc.0, *x2, *y2);
                        }
                    }
                }
                DrawOp::Polyline {
                    points,
                    color,
                    width,
                } => {
                    if points.len() >= 2 {
                        let pen = OwnedPen(unsafe {
                            CreatePen(PS_SOLID, (*width).max(1), color.to_colorref())
                        });
                        if !pen.0.is_null() {
                            let _pen_sel = SelectedGdiObj {
                                hdc: mem_dc.0,
                                prev: unsafe { SelectObject(mem_dc.0, pen.0 as HGDIOBJ) },
                            };
                            let pts: Vec<POINT> =
                                points.iter().map(|&(x, y)| POINT { x, y }).collect();
                            unsafe {
                                let _ = Polyline(mem_dc.0, pts.as_ptr(), pts.len() as i32);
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
                } => {
                    let font = if *mono {
                        self.font_mono.0
                    } else if *bold {
                        self.font_ui_bold.0
                    } else {
                        self.font_ui.0
                    };
                    let _font_sel = if !font.is_null() {
                        Some(SelectedGdiObj {
                            hdc: mem_dc.0,
                            prev: unsafe { SelectObject(mem_dc.0, font as HGDIOBJ) },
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
                    unsafe {
                        SetTextColor(mem_dc.0, color.to_colorref());
                        let _ = DrawTextW(
                            mem_dc.0,
                            wide.as_ptr(),
                            wide.len() as i32,
                            &mut rc,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                    }
                }
            }
        }

        unsafe {
            let _ = BitBlt(win_dc.hdc, 0, 0, w, h, mem_dc.0, 0, 0, SRCCOPY);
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
    use super::{current_gdi_object_count, DrawOp, NativeWindow, Rgb};

    #[test]
    fn native_gdi_window_renders_frames_with_zero_gdi_object_leak() {
        let _lock = crate::GDI_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut win =
            NativeWindow::create("TaskGov-RS GDI Unit Test", 800, 480, false).expect("create win");
        let ops = vec![
            DrawOp::FillRect {
                x: 0,
                y: 0,
                w: 800,
                h: 480,
                color: Rgb(15, 23, 42),
            },
            DrawOp::StrokeRect {
                x: 10,
                y: 10,
                w: 200,
                h: 100,
                color: Rgb(56, 189, 248),
            },
            DrawOp::Polyline {
                points: vec![(15, 90), (60, 40), (120, 70), (195, 25)],
                color: Rgb(34, 197, 94),
                width: 2,
            },
            DrawOp::Text {
                x: 16,
                y: 16,
                w: 180,
                h: 20,
                text: "CPU 12.3%".into(),
                color: Rgb(248, 250, 252),
                bold: true,
                mono: false,
            },
        ];

        // Warm up 2 frames, then verify 20 frames leak strictly 0 GDI objects.
        win.render_ops(&ops).expect("warmup render 1");
        win.render_ops(&ops).expect("warmup render 2");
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
    }
}
