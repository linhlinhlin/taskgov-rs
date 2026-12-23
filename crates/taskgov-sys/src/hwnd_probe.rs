//! Real Win32 Foreground Window (`HWND`) message-loop + GDI paint latency probe.
//!
//! Spawns a genuine Win32 GUI message-pump thread owning a real `HWND` (`CreateWindowExW`)
//! at Normal thread priority (identical to real user desktop applications) and measures
//! synchronous `SendMessageTimeoutW(WM_APP_PING)` round-trip dispatch + GDI paint latency
//! via `QueryPerformanceCounter` (`QpcClock`).

use core::mem::zeroed;
use core::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_TIMEOUT, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC, DeleteObject,
    DrawTextW, FillRect, GetDC, ReleaseDC, SelectObject, SetBkMode, SetTextColor, ValidateRect,
    DT_LEFT, DT_SINGLELINE, DT_VCENTER, HGDIOBJ, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, IsWindow,
    MsgWaitForMultipleObjectsEx, PeekMessageW, PostMessageW, PostQuitMessage, PostThreadMessageW,
    RegisterClassExW, SendMessageTimeoutW, ShowWindow, TranslateMessage, UnregisterClassW,
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT,
    SMTO_ABORTIFHUNG, SW_SHOWNOACTIVATE, WM_APP, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_NULL,
    WM_PAINT, WM_QUIT, WNDCLASSEXW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use crate::timer::QpcClock;
use crate::{SysError, SysResult};

const WM_APP_PING: u32 = WM_APP + 1;
const PING_ACK_MAGIC: usize = 0x5447_4F4B; // "TGOK"
static PROBE_CLASS_SEQ: AtomicU64 = AtomicU64::new(1);

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

unsafe extern "system" fn probe_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let _ = ValidateRect(hwnd, ptr::null());
            0
        }
        WM_APP_PING => {
            // Execute a genuine Win32 GDI paint pass on the GUI thread.
            // `lparam` specifies the number of 64 KiB UI layout/software-canvas raster passes
            // executed before double-buffered GDI `BitBlt`:
            // - `0`: minimal `FillRect` + `DrawTextW` ping (~0.2 ms unloaded)
            // - `> 0`: realistic 60 FPS desktop UI frame (layout + canvas raster + 800x480
            //   double-buffered GDI `BitBlt`, e.g. `lparam = 24` -> ~3.5-4.5 ms unloaded, <27%
            //   of a 16.67 ms 60 FPS frame budget) with strictly zero GDI leaks.
            let work_passes = (lparam as usize).min(64);
            let hdc = GetDC(hwnd);
            if !hdc.is_null() {
                let mut rc: RECT = zeroed();
                let _ = GetClientRect(hwnd, &mut rc);
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);

                if work_passes > 0 {
                    let mut tile = [0x3Cu8; 64 * 1024];
                    let mut acc: u64 = (wparam as u64).wrapping_add(0x9E37_79B9_7F4A_7C15);
                    for pass in 0..(work_passes as u64) {
                        for chunk in tile.chunks_mut(16) {
                            acc = acc
                                .wrapping_mul(6364136223846793005)
                                .wrapping_add(pass ^ (chunk[0] as u64));
                            chunk[0] = chunk[0].wrapping_add(acc as u8);
                        }
                    }
                    core::hint::black_box(acc);
                    core::hint::black_box(tile[0]);

                    let mem_dc = CreateCompatibleDC(hdc);
                    if !mem_dc.is_null() {
                        let bmp = CreateCompatibleBitmap(hdc, w, h);
                        if !bmp.is_null() {
                            let old_bmp = SelectObject(mem_dc, bmp as HGDIOBJ);
                            let br = CreateSolidBrush(0x002A_170F);
                            if !br.is_null() {
                                let _ = FillRect(mem_dc, &rc, br);
                                let _ = DeleteObject(br as HGDIOBJ);
                            }
                            SetBkMode(mem_dc, TRANSPARENT as i32);
                            SetTextColor(mem_dc, 0x00F9_F5F1);
                            let label: [u16; 22] = [
                                b'T' as u16,
                                b'a' as u16,
                                b's' as u16,
                                b'k' as u16,
                                b'G' as u16,
                                b'o' as u16,
                                b'v' as u16,
                                b' ' as u16,
                                b'H' as u16,
                                b'W' as u16,
                                b'N' as u16,
                                b'D' as u16,
                                b' ' as u16,
                                b'U' as u16,
                                b'I' as u16,
                                b' ' as u16,
                                b'P' as u16,
                                b'r' as u16,
                                b'o' as u16,
                                b'b' as u16,
                                b'e' as u16,
                                0,
                            ];
                            for row in 0..8i32 {
                                let mut row_rc = RECT {
                                    left: 12,
                                    top: 12 + row * 24,
                                    right: w.saturating_sub(12),
                                    bottom: 34 + row * 24,
                                };
                                let _ = DrawTextW(
                                    mem_dc,
                                    label.as_ptr(),
                                    21,
                                    &mut row_rc,
                                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                                );
                            }
                            let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
                            let _ = SelectObject(mem_dc, old_bmp);
                            let _ = DeleteObject(bmp as HGDIOBJ);
                        }
                        let _ = DeleteDC(mem_dc);
                    }
                } else {
                    let br = CreateSolidBrush(0x002A_170F);
                    if !br.is_null() {
                        let _ = FillRect(hdc, &rc, br);
                        let _ = DeleteObject(br as HGDIOBJ);
                    }
                    SetBkMode(hdc, TRANSPARENT as i32);
                    SetTextColor(hdc, 0x00F9_F5F1);
                    let label: [u16; 22] = [
                        b'T' as u16,
                        b'a' as u16,
                        b's' as u16,
                        b'k' as u16,
                        b'G' as u16,
                        b'o' as u16,
                        b'v' as u16,
                        b' ' as u16,
                        b'H' as u16,
                        b'W' as u16,
                        b'N' as u16,
                        b'D' as u16,
                        b' ' as u16,
                        b'U' as u16,
                        b'I' as u16,
                        b' ' as u16,
                        b'P' as u16,
                        b'r' as u16,
                        b'o' as u16,
                        b'b' as u16,
                        b'e' as u16,
                        0,
                    ];
                    let _ = DrawTextW(
                        hdc,
                        label.as_ptr(),
                        21,
                        &mut rc,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );
                }
                let _ = ReleaseDC(hwnd, hdc);
            }
            PING_ACK_MAGIC as LRESULT
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Real Win32 `HWND` message-loop responsiveness probe with deterministic bounded RAII cleanup.
#[must_use = "HwndLatencyProbe closes its Win32 window and joins its GUI thread on Drop"]
pub struct HwndLatencyProbe {
    hwnd_raw: usize,
    thread_id: u32,
    stop_flag: Arc<AtomicBool>,
    clock: QpcClock,
    handle: Option<thread::JoinHandle<()>>,
}

impl HwndLatencyProbe {
    /// Spawns a Normal-priority Win32 GUI message-pump thread owning a real `HWND`.
    pub fn start(visible: bool) -> SysResult<Self> {
        let clock = QpcClock::new()?;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop_flag);
        let (tx, rx) = mpsc::sync_channel::<SysResult<(usize, u32)>>(1);

        let handle = thread::Builder::new()
            .name("taskgov-hwnd-probe".into())
            .spawn(move || unsafe {
                let hinstance: HINSTANCE = GetModuleHandleW(ptr::null());
                let seq = PROBE_CLASS_SEQ.fetch_add(1, Ordering::Relaxed);
                let class_name = format!("TaskGovHwndProbe_{}_{}", std::process::id(), seq);
                let class_wide = to_wide_nul(&class_name);
                let title_wide = to_wide_nul("TaskGov-RS Foreground Responsiveness Probe");

                let wc = WNDCLASSEXW {
                    cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(probe_wndproc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: ptr::null_mut(),
                    hCursor: ptr::null_mut(),
                    hbrBackground: ptr::null_mut(),
                    lpszMenuName: ptr::null(),
                    lpszClassName: class_wide.as_ptr(),
                    hIconSm: ptr::null_mut(),
                };
                if RegisterClassExW(&wc) == 0 {
                    let _ = tx.send(Err(SysError::Win32 {
                        api: "RegisterClassExW(HwndLatencyProbe)",
                        code: GetLastError(),
                    }));
                    return;
                }

                let style = if visible {
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE
                } else {
                    WS_OVERLAPPEDWINDOW
                };
                let hwnd = CreateWindowExW(
                    0,
                    class_wide.as_ptr(),
                    title_wide.as_ptr(),
                    style,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    800,
                    480,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    hinstance,
                    ptr::null(),
                );
                if hwnd.is_null() {
                    let code = GetLastError();
                    let _ = UnregisterClassW(class_wide.as_ptr(), hinstance);
                    let _ = tx.send(Err(SysError::Win32 {
                        api: "CreateWindowExW(HwndLatencyProbe)",
                        code,
                    }));
                    return;
                }
                if visible {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }

                let tid = GetCurrentThreadId();
                let _ = tx.send(Ok((hwnd as usize, tid)));

                let mut msg: MSG = zeroed();
                while !worker_stop.load(Ordering::Acquire) {
                    let _ = MsgWaitForMultipleObjectsEx(
                        0,
                        ptr::null(),
                        100,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    );
                    let mut quit = false;
                    while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        if msg.message == WM_QUIT {
                            quit = true;
                            break;
                        }
                        let _ = TranslateMessage(&msg);
                        let _ = DispatchMessageW(&msg);
                    }
                    if quit {
                        break;
                    }
                }
                if IsWindow(hwnd) != 0 {
                    let _ = DestroyWindow(hwnd);
                    while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        let _ = DispatchMessageW(&msg);
                    }
                }
                let _ = UnregisterClassW(class_wide.as_ptr(), hinstance);
            })
            .map_err(|_| SysError::InvalidHandle {
                api: "thread::spawn(taskgov-hwnd-probe)",
            })?;

        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok((hwnd_raw, thread_id))) => Ok(Self {
                hwnd_raw,
                thread_id,
                stop_flag,
                clock,
                handle: Some(handle),
            }),
            Ok(Err(err)) => {
                stop_flag.store(true, Ordering::Release);
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                stop_flag.store(true, Ordering::Release);
                let _ = handle.join();
                Err(SysError::InvalidHandle {
                    api: "HwndLatencyProbe(init_timeout)",
                })
            }
        }
    }

    /// Measures one synchronous Win32 `SendMessageTimeoutW(WM_APP_PING)` + lightweight GDI paint
    /// round-trip latency in milliseconds. Returns `Ok(None)` if the UI thread hung past `timeout_ms`.
    pub fn ping_roundtrip_ms(&self, timeout_ms: u32) -> SysResult<Option<f64>> {
        self.ping_frame_roundtrip_ms(timeout_ms, 0, 0)
    }

    /// Measures one synchronous Win32 `SendMessageTimeoutW(WM_APP_PING)` UI frame dispatch.
    /// `work_passes == 0` runs a lightweight GDI ping; `work_passes > 0` runs a realistic
    /// double-buffered 800x480 GDI `BitBlt` + `work_passes * 64 KiB` UI rasterization frame.
    pub fn ping_frame_roundtrip_ms(
        &self,
        timeout_ms: u32,
        work_passes: usize,
        frame_seq: usize,
    ) -> SysResult<Option<f64>> {
        let mut ack: usize = 0;
        let t0 = self.clock.now_ticks();
        let rc = unsafe {
            SendMessageTimeoutW(
                self.hwnd_raw as HWND,
                WM_APP_PING,
                frame_seq,
                work_passes.min(64) as LPARAM,
                SMTO_ABORTIFHUNG,
                timeout_ms.max(50),
                &mut ack,
            )
        };
        let t1 = self.clock.now_ticks();
        if rc == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_TIMEOUT {
                return Ok(None);
            }
            return Err(SysError::Win32 {
                api: "SendMessageTimeoutW(WM_APP_PING)",
                code: err,
            });
        }
        if ack != PING_ACK_MAGIC {
            return Err(SysError::InvalidHandle {
                api: "SendMessageTimeoutW(unexpected_ack)",
            });
        }
        Ok(Some(self.clock.elapsed_us(t0, t1) / 1_000.0))
    }
}

impl Drop for HwndLatencyProbe {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if self.hwnd_raw != 0 {
            unsafe {
                let _ = PostMessageW(self.hwnd_raw as HWND, WM_CLOSE, 0, 0);
            }
        }
        if self.thread_id != 0 {
            unsafe {
                // Wake MsgWaitForMultipleObjectsEx without prematurely posting WM_QUIT ahead of WM_CLOSE.
                let _ = PostThreadMessageW(self.thread_id, WM_NULL, 0, 0);
            }
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::HwndLatencyProbe;
    use crate::native_gui::current_gdi_object_count;

    #[test]
    fn hwnd_probe_measures_real_win32_message_roundtrip_without_gdi_leaks() {
        let _lock = crate::GDI_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let probe = HwndLatencyProbe::start(false).expect("start HwndLatencyProbe");
        // Warm up two pings (light + rich double-buffered frame) so lazy GDI caches settle.
        let _ = probe.ping_roundtrip_ms(1_000).expect("warmup ping 1");
        let _ = probe
            .ping_frame_roundtrip_ms(1_000, 2, 1)
            .expect("warmup rich frame");
        let gdi_before = current_gdi_object_count();
        for seq in 0..20usize {
            let ms = probe
                .ping_frame_roundtrip_ms(1_000, if seq % 2 == 0 { 2 } else { 0 }, seq)
                .expect("ping ok")
                .expect("probe should not hang unloaded");
            assert!(
                ms.is_finite() && (0.0..500.0).contains(&ms),
                "unexpected {ms}ms"
            );
        }
        let gdi_after = current_gdi_object_count();
        assert_eq!(gdi_before, gdi_after, "HwndLatencyProbe leaked GDI objects");
        drop(probe);
    }
}
