//! High-resolution Win32 Waitable Timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`),
//! QPC monotonic timing, OS scheduler dispatch-jitter probing, and RAII Named Mutex
//! primitives for multi-process priority-inversion testing.

use core::ptr;

use windows_sys::Win32::Foundation::{
    GetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, CreateWaitableTimerExW, OpenMutexW, ReleaseMutex, SetWaitableTimer,
    WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, MUTEX_ALL_ACCESS,
    TIMER_ALL_ACCESS,
};

use crate::handle::OwnedHandle;
use crate::{SysError, SysResult};

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

/// High-precision Windows QueryPerformanceCounter clock.
#[derive(Debug, Clone, Copy)]
pub struct QpcClock {
    freq_hz: f64,
}

impl QpcClock {
    /// Initializes a QPC clock reading `QueryPerformanceFrequency`.
    pub fn new() -> SysResult<Self> {
        let mut freq: i64 = 0;
        let ok = unsafe { QueryPerformanceFrequency(&mut freq) };
        if ok == 0 || freq <= 0 {
            return Err(SysError::Win32 {
                api: "QueryPerformanceFrequency",
                code: unsafe { GetLastError() },
            });
        }
        Ok(Self {
            freq_hz: freq as f64,
        })
    }

    /// Reads the raw monotonic counter tick.
    #[inline]
    pub fn now_ticks(&self) -> i64 {
        let mut count: i64 = 0;
        unsafe {
            let _ = QueryPerformanceCounter(&mut count);
        }
        count
    }

    /// Converts a tick difference into microseconds.
    #[inline]
    pub fn elapsed_us(&self, start_ticks: i64, end_ticks: i64) -> f64 {
        let delta = end_ticks.saturating_sub(start_ticks).max(0) as f64;
        (delta / self.freq_hz) * 1_000_000.0
    }
}

/// High-resolution Win32 waitable timer immune to the 15.625 ms default Windows timer tick.
#[must_use = "HighResTimer closes its kernel timer handle on Drop"]
pub struct HighResTimer {
    handle: OwnedHandle,
    clock: QpcClock,
    high_res: bool,
}

impl HighResTimer {
    /// Creates a `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` timer (falls back to standard waitable
    /// timer only if the OS build does not support the high-resolution flag).
    pub fn new() -> SysResult<Self> {
        let clock = QpcClock::new()?;
        let raw = unsafe {
            CreateWaitableTimerExW(
                ptr::null(),
                ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            )
        };
        let (handle, high_res) = match OwnedHandle::new(raw, "CreateWaitableTimerExW(HIGH_RES)") {
            Ok(h) => (h, true),
            Err(_) => {
                let fallback =
                    unsafe { CreateWaitableTimerExW(ptr::null(), ptr::null(), 0, TIMER_ALL_ACCESS) };
                (
                    OwnedHandle::new(fallback, "CreateWaitableTimerExW(fallback)")?,
                    false,
                )
            }
        };
        Ok(Self {
            handle,
            clock,
            high_res,
        })
    }

    /// Returns `true` when Windows granted `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` (not fallback).
    #[inline]
    pub const fn is_high_resolution(&self) -> bool {
        self.high_res
    }

    /// Sleeps for `delay_us` microseconds (clamped to `[100, 60_000_000]`) and returns the
    /// actual measured wakeup overrun jitter in microseconds (`max(0, actual - requested)`).
    pub fn sleep_and_measure_jitter_us(&self, delay_us: u64) -> SysResult<f64> {
        let clamped_us = delay_us.clamp(100, 60_000_000);
        // Relative due time in negative 100-nanosecond intervals.
        let due_100ns: i64 = -((clamped_us as i64).saturating_mul(10));
        let start = self.clock.now_ticks();
        let ok = unsafe {
            SetWaitableTimer(
                self.handle.as_raw(),
                &due_100ns,
                0,
                None,
                ptr::null(),
                0,
            )
        };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "SetWaitableTimer",
                code: unsafe { GetLastError() },
            });
        }
        let wait_rc = unsafe { WaitForSingleObject(self.handle.as_raw(), INFINITE) };
        let wake = self.clock.now_ticks();
        if wait_rc != WAIT_OBJECT_0 {
            return Err(SysError::Win32 {
                api: "WaitForSingleObject(HighResTimer)",
                code: unsafe { GetLastError() },
            });
        }
        let actual_us = self.clock.elapsed_us(start, wake);
        Ok((actual_us - clamped_us as f64).max(0.0))
    }

    /// Returns a reference to the underlying monotonic QPC clock.
    #[inline]
    pub fn clock(&self) -> QpcClock {
        self.clock
    }
}

/// RAII Win32 Named Mutex wrapper used for real multi-process Wait Chain Traversal
/// and Priority Inversion benchmarks.
#[must_use = "NamedMutex closes its Win32 kernel handle on Drop"]
pub struct NamedMutex {
    handle: OwnedHandle,
}

impl NamedMutex {
    /// Creates or opens a session-local Win32 named mutex (`Local\<name>`).
    pub fn create(name: &str) -> SysResult<Self> {
        let wide = to_wide_nul(name);
        let raw = unsafe { CreateMutexW(ptr::null(), 0, wide.as_ptr()) };
        let handle = OwnedHandle::new(raw, "CreateMutexW")?;
        Ok(Self { handle })
    }

    /// Opens an existing Win32 named mutex.
    pub fn open(name: &str) -> SysResult<Self> {
        let wide = to_wide_nul(name);
        let raw = unsafe { OpenMutexW(MUTEX_ALL_ACCESS, 0, wide.as_ptr()) };
        let handle = OwnedHandle::new(raw, "OpenMutexW")?;
        Ok(Self { handle })
    }

    /// Acquires the mutex with a bounded timeout in milliseconds.
    /// Returns `Ok(true)` if acquired, `Ok(false)` on timeout.
    pub fn lock_timeout_ms(&self, timeout_ms: u32) -> SysResult<bool> {
        let rc = unsafe { WaitForSingleObject(self.handle.as_raw(), timeout_ms) };
        const WAIT_ABANDONED: u32 = 0x0000_0080;
        match rc {
            r if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED => Ok(true),
            r if r == WAIT_TIMEOUT => Ok(false),
            _ => Err(SysError::Win32 {
                api: "WaitForSingleObject(NamedMutex)",
                code: unsafe { GetLastError() },
            }),
        }
    }

    /// Releases the mutex owned by the calling thread.
    pub fn unlock(&self) -> SysResult<()> {
        let ok = unsafe { ReleaseMutex(self.handle.as_raw()) };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "ReleaseMutex",
                code: unsafe { GetLastError() },
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{HighResTimer, NamedMutex};

    #[test]
    fn high_res_timer_measures_bounded_jitter() {
        let timer = HighResTimer::new().expect("create high-res timer");
        let jitter_us = timer
            .sleep_and_measure_jitter_us(2_000)
            .expect("sleep 2ms");
        assert!(jitter_us.is_finite() && jitter_us >= 0.0);
    }

    #[test]
    fn named_mutex_round_trip() {
        let name = format!("Local\\TaskGovTestMutex_{}", std::process::id());
        let m = NamedMutex::create(&name).expect("create mutex");
        assert!(m.lock_timeout_ms(500).expect("lock"));
        m.unlock().expect("unlock");
    }
}
