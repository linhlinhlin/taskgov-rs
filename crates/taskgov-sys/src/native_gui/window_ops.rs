//! `NativeWindow` lifecycle, DWM chrome, message pump, persistent-DIB rendering & BMP export.

use core::mem::zeroed;
use core::ptr;
use std::path::Path;
use std::sync::atomic::Ordering;

use windows_sys::Win32::Foundation::{COLORREF, HWND, RECT};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{BitBlt, GdiFlush, GetDC, SRCCOPY};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DispatchMessageW, GetClientRect, LoadCursorW, PeekMessageW, SetCursor,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, UnregisterClassW, GWLP_USERDATA, IDC_ARROW,
    IDC_HAND, MSG, PM_REMOVE, SW_SHOW, WM_QUIT,
};

use super::bmp::write_dib_bmp_from_backbuffer;
use super::gdi::{paint_draw_ops_hybrid, prewarm_font_set, FontSet, WindowDc};
use super::{to_logical_span_ceil, DrawOp, GuiEvent, NativeWindow, RenderState, Rgb};
use crate::{SysError, SysResult};

impl NativeWindow {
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

pub(super) fn physical_client_size(hwnd: HWND) -> (i32, i32) {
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
    use super::super::{current_gdi_object_count, DrawOp, FontTier, NativeWindow, Rgb};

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
