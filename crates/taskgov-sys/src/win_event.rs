//! Event-driven Win32 foreground window watcher (`SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`).
//!
//! Runs a zero-CPU-idle background thread waiting inside `MsgWaitForMultipleObjectsEx`
//! (200ms bounded cancellation poll + immediate wake on window events) without DLL injection
//! (`WINEVENT_OUTOFCONTEXT`), guaranteeing deterministic bounded teardown even if
//! `PostThreadMessageW(WM_QUIT)` fails or initialization times out (`B04`).

use core::mem::zeroed;
use core::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{GetLastError, HWND};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetWindowThreadProcessId, MsgWaitForMultipleObjectsEx, PeekMessageW,
    PostThreadMessageW, EVENT_SYSTEM_FOREGROUND, MSG, MWMO_INPUTAVAILABLE, PM_NOREMOVE, PM_REMOVE,
    QS_ALLINPUT, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_QUIT,
};

use crate::actuator::query_process_creation_time;
use crate::process::get_foreground_pid;
use crate::{SysError, SysResult};

static LATEST_FG_PID: AtomicU32 = AtomicU32::new(0);
static FG_EVENT_SEQ: AtomicU64 = AtomicU64::new(0);
static FG_NOTIFY: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();

fn notify_pair() -> &'static (Mutex<u64>, Condvar) {
    FG_NOTIFY.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

fn publish_foreground_pid(pid: u32) {
    LATEST_FG_PID.store(pid, Ordering::Release);
    let next_seq = FG_EVENT_SEQ.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    let (lock, cv) = notify_pair();
    if let Ok(mut guard) = lock.lock() {
        *guard = next_seq;
        cv.notify_all();
    }
}

unsafe extern "system" fn foreground_event_callback(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND || id_object != 0 {
        return;
    }
    if hwnd.is_null() {
        // Explicit clear when foreground window vanishes (desktop/lock screen, `B06`).
        publish_foreground_pid(0);
        return;
    }
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    publish_foreground_pid(pid);
}

/// RAII wrapper around an out-of-context Win32 `EVENT_SYSTEM_FOREGROUND` watcher thread.
///
/// Guarantees deterministic bounded teardown (`B04`): an independent `stop_flag` plus
/// 200ms `MsgWaitForMultipleObjectsEx` timeout guarantees the worker thread ALWAYS exits
/// even if `PostThreadMessageW(WM_QUIT)` fails or hook startup times out.
pub struct ForegroundEventWatcher {
    thread_id: u32,
    stop_flag: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl ForegroundEventWatcher {
    /// Starts the WinEvent message-pump thread and seeds the initial foreground PID.
    pub fn start() -> SysResult<Self> {
        let initial_pid = get_foreground_pid().unwrap_or(0);
        LATEST_FG_PID.store(initial_pid, Ordering::Release);

        let stop_flag = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop_flag);
        let (tx, rx) = mpsc::sync_channel::<SysResult<u32>>(1);

        let handle = thread::Builder::new()
            .name("taskgov-win-event".into())
            .spawn(move || unsafe {
                if worker_stop.load(Ordering::Acquire) {
                    return;
                }
                // Force Win32 message queue creation BEFORE publishing thread ID so
                // `PostThreadMessageW(WM_QUIT)` from `Drop` can never race queue init.
                let mut msg: MSG = zeroed();
                let _ = PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);
                let tid = GetCurrentThreadId();

                let hook = SetWinEventHook(
                    EVENT_SYSTEM_FOREGROUND,
                    EVENT_SYSTEM_FOREGROUND,
                    ptr::null_mut(),
                    Some(foreground_event_callback),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                if hook.is_null() {
                    let _ = tx.send(Err(SysError::Win32 {
                        api: "SetWinEventHook(EVENT_SYSTEM_FOREGROUND)",
                        code: GetLastError(),
                    }));
                    return;
                }
                let _ = tx.send(Ok(tid));

                while !worker_stop.load(Ordering::Acquire) {
                    let _ = MsgWaitForMultipleObjectsEx(
                        0,
                        ptr::null(),
                        200,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    );
                    if worker_stop.load(Ordering::Acquire) {
                        break;
                    }
                    let mut quit = false;
                    while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        if msg.message == WM_QUIT {
                            quit = true;
                            break;
                        }
                        DispatchMessageW(&msg);
                    }
                    if quit {
                        break;
                    }
                }
                let _ = UnhookWinEvent(hook);
            })
            .map_err(|_| SysError::InvalidHandle {
                api: "thread::spawn(taskgov-win-event)",
            })?;

        match rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                stop_flag,
                handle: Some(handle),
            }),
            Ok(Err(err)) => {
                stop_flag.store(true, Ordering::Release);
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                // Signal stop_flag BEFORE joining so startup timeout can NEVER hang (`B04`).
                stop_flag.store(true, Ordering::Release);
                let _ = handle.join();
                Err(SysError::InvalidHandle {
                    api: "SetWinEventHook(init_timeout)",
                })
            }
        }
    }

    /// Directly revalidates live foreground window ownership via `GetForegroundWindow()`
    /// and queries its kernel `creation_time_100ns` (`B06`), returning `None` for the
    /// timestamp (never sentinel `0`) if a lower-integrity caller cannot open an elevated
    /// foreground process so the privileged Session-0 service can anchor it itself (`B06-R1`).
    pub fn query_verified_foreground(&self) -> Option<(u32, Option<i64>)> {
        match get_foreground_pid() {
            Some(pid) if pid > 0 => {
                LATEST_FG_PID.store(pid, Ordering::Release);
                let ct = query_process_creation_time(pid).ok().filter(|&v| v > 0);
                Some((pid, ct))
            }
            _ => {
                LATEST_FG_PID.store(0, Ordering::Release);
                None
            }
        }
    }

    /// Monotonic counter incremented on every Win32 `EVENT_SYSTEM_FOREGROUND` notification.
    pub fn sequence(&self) -> u64 {
        FG_EVENT_SEQ.load(Ordering::Acquire)
    }

    /// Waits up to `timeout` for a foreground change beyond `last_seq`.
    pub fn wait_for_change(&self, last_seq: u64, timeout: Duration) -> (u64, bool) {
        let (lock, cv) = notify_pair();
        let Ok(guard) = lock.lock() else {
            thread::sleep(timeout);
            let s = FG_EVENT_SEQ.load(Ordering::Acquire);
            return (s, s != last_seq);
        };
        if *guard != last_seq {
            return (*guard, true);
        }
        match cv.wait_timeout(guard, timeout) {
            Ok((g, _)) => (*g, *g != last_seq),
            Err(_) => {
                let s = FG_EVENT_SEQ.load(Ordering::Acquire);
                (s, s != last_seq)
            }
        }
    }
}

impl Drop for ForegroundEventWatcher {
    fn drop(&mut self) {
        // Set independent cancellation flag FIRST so teardown is bounded even if PostThreadMessageW fails (`B04`).
        self.stop_flag.store(true, Ordering::Release);
        if self.thread_id != 0 {
            for _ in 0..3 {
                let ok = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
                if ok != 0 {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ForegroundEventWatcher;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    #[test]
    fn foreground_event_watcher_starts_waits_and_stops_cleanly() {
        let _lock = crate::GDI_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let watcher = ForegroundEventWatcher::start().expect("start ForegroundEventWatcher");
        let seq0 = watcher.sequence();
        let (_seq1, _changed) = watcher.wait_for_change(seq0, Duration::from_millis(30));
        let _ = watcher.query_verified_foreground();
        drop(watcher);
    }

    #[test]
    fn b04_watcher_exits_boundedly_via_stop_flag_without_wm_quit() {
        let _lock = crate::GDI_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let mut watcher = ForegroundEventWatcher::start().expect("start watcher");
        // Simulate PostThreadMessageW failure by zeroing thread_id before Drop;
        // stop_flag + 200ms MsgWaitForMultipleObjectsEx must STILL exit cleanly and quickly!
        watcher.thread_id = 0;
        let t0 = Instant::now();
        watcher.stop_flag.store(true, Ordering::Release);
        drop(watcher);
        assert!(
            t0.elapsed() < Duration::from_millis(800),
            "B04: watcher Drop must terminate boundedly even when PostThreadMessageW is unavailable"
        );
    }
}
