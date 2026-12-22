//! GPU utilization and dedicated VRAM telemetry via Windows PDH (`pdh.dll`).
//!
//! Uses RAII (`Drop` -> `PdhCloseQuery`) and reusable scratch buffers so 24/7 polling
//! incurs zero handle leaks and minimal steady-state heap allocation.

use core::mem::size_of;
use core::ptr;
use std::collections::HashMap;

use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W,
    PDH_FMT_DOUBLE, PDH_FMT_LARGE, PDH_MORE_DATA,
};

use crate::{SysError, SysResult};

const PDH_ERROR_SUCCESS: u32 = 0;

/// Snapshot of system-wide GPU utilization, dedicated VRAM, and shared GPU memory usage.
#[derive(Debug, Clone, Copy, Default)]
pub struct GpuTelemetryRaw {
    /// Peak utilization across GPU engine types (matches Windows Task Manager semantics, 0..=100%).
    pub utilization_percent: f32,
    /// Sum of dedicated GPU memory currently in use across discrete adapters (bytes).
    pub dedicated_used_bytes: u64,
    /// Sum of shared GPU memory currently in use across integrated/discrete adapters (bytes).
    pub shared_used_bytes: u64,
}

/// Stateful, RAII-managed PDH query for Windows GPU Engine & Adapter Memory counters.
#[must_use = "GpuMonitor closes its PDH query handle on Drop"]
pub struct GpuMonitor {
    query: isize,
    engine_counter: isize,
    dedicated_mem_counter: isize,
    shared_mem_counter: isize,
    warmed_up: bool,
    engine_buf: Vec<u8>,
    memory_buf: Vec<u8>,
    engine_totals: HashMap<String, f64>,
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

impl GpuMonitor {
    /// Opens a PDH query with `\GPU Engine(*)\Utilization Percentage` and
    /// `\GPU Adapter Memory(*)\Dedicated Usage`.
    ///
    /// Returns `Err` if GPU performance counters are unavailable (e.g., headless VM or
    /// restricted environment), allowing callers to degrade gracefully.
    pub fn open() -> SysResult<Self> {
        let mut query: isize = 0;
        let status = unsafe { PdhOpenQueryW(ptr::null(), 0, &mut query) };
        if status != PDH_ERROR_SUCCESS || query == 0 {
            return Err(SysError::Win32 {
                api: "PdhOpenQueryW",
                code: status,
            });
        }

        let engine_path = to_wide_nul(r"\GPU Engine(*)\Utilization Percentage");
        let mut engine_counter: isize = 0;
        let s1 = unsafe { PdhAddEnglishCounterW(query, engine_path.as_ptr(), 0, &mut engine_counter) };
        if s1 != PDH_ERROR_SUCCESS {
            unsafe {
                let _ = PdhCloseQuery(query);
            }
            return Err(SysError::Win32 {
                api: "PdhAddEnglishCounterW(GPU Engine)",
                code: s1,
            });
        }

        let ded_path = to_wide_nul(r"\GPU Adapter Memory(*)\Dedicated Usage");
        let mut dedicated_mem_counter: isize = 0;
        let s2 = unsafe {
            PdhAddEnglishCounterW(query, ded_path.as_ptr(), 0, &mut dedicated_mem_counter)
        };
        if s2 != PDH_ERROR_SUCCESS {
            dedicated_mem_counter = 0;
        }

        let shared_path = to_wide_nul(r"\GPU Adapter Memory(*)\Shared Usage");
        let mut shared_mem_counter: isize = 0;
        let s3 = unsafe {
            PdhAddEnglishCounterW(query, shared_path.as_ptr(), 0, &mut shared_mem_counter)
        };
        if s3 != PDH_ERROR_SUCCESS {
            shared_mem_counter = 0;
        }

        let mut monitor = Self {
            query,
            engine_counter,
            dedicated_mem_counter,
            shared_mem_counter,
            warmed_up: false,
            engine_buf: Vec::with_capacity(64 * 1024),
            memory_buf: Vec::with_capacity(8 * 1024),
            engine_totals: HashMap::with_capacity(16),
        };

        // Prime first raw sample so the next call has a valid rate delta.
        let _ = monitor.collect_raw();
        monitor.warmed_up = true;
        Ok(monitor)
    }

    fn collect_raw(&self) -> SysResult<()> {
        let status = unsafe { PdhCollectQueryData(self.query) };
        if status != PDH_ERROR_SUCCESS {
            return Err(SysError::Win32 {
                api: "PdhCollectQueryData",
                code: status,
            });
        }
        Ok(())
    }

    /// Collects the latest GPU utilization (%) and dedicated VRAM usage (bytes).
    pub fn sample(&mut self) -> SysResult<GpuTelemetryRaw> {
        self.collect_raw()?;

        let utilization_percent = if self.warmed_up {
            self.read_gpu_utilization()
        } else {
            self.warmed_up = true;
            0.0
        };

        let dedicated_used_bytes = if self.dedicated_mem_counter != 0 {
            self.read_memory_counter(self.dedicated_mem_counter)
        } else {
            0
        };
        let shared_used_bytes = if self.shared_mem_counter != 0 {
            self.read_memory_counter(self.shared_mem_counter)
        } else {
            0
        };

        Ok(GpuTelemetryRaw {
            utilization_percent,
            dedicated_used_bytes,
            shared_used_bytes,
        })
    }

    fn read_gpu_utilization(&mut self) -> f32 {
        let item_count = match fetch_counter_array(
            self.engine_counter,
            PDH_FMT_DOUBLE,
            &mut self.engine_buf,
        ) {
            Some(n) => n,
            None => return 0.0,
        };

        self.engine_totals.clear();
        let items_ptr = self.engine_buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W;
        for i in 0..item_count {
            let item = unsafe { &*items_ptr.add(i) };
            let cstatus = item.FmtValue.CStatus;
            if cstatus != PDH_CSTATUS_VALID_DATA && cstatus != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            let val = unsafe { item.FmtValue.Anonymous.doubleValue };
            if !val.is_finite() || val <= 0.0 {
                continue;
            }
            let key = parse_engine_bucket(item.szName);
            if let Some(entry) = self.engine_totals.get_mut(key.as_str()) {
                *entry += val;
            } else {
                self.engine_totals.insert(key, val);
            }
        }

        let max_util = self
            .engine_totals
            .values()
            .copied()
            .fold(0.0_f64, f64::max);
        max_util.clamp(0.0, 100.0) as f32
    }

    fn read_memory_counter(&mut self, counter: isize) -> u64 {
        let item_count = match fetch_counter_array(counter, PDH_FMT_LARGE, &mut self.memory_buf) {
            Some(n) => n,
            None => return 0,
        };

        let mut total: u64 = 0;
        let items_ptr = self.memory_buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W;
        for i in 0..item_count {
            let item = unsafe { &*items_ptr.add(i) };
            let cstatus = item.FmtValue.CStatus;
            if cstatus != PDH_CSTATUS_VALID_DATA && cstatus != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            let val = unsafe { item.FmtValue.Anonymous.largeValue };
            if val > 0 {
                total = total.saturating_add(val as u64);
            }
        }
        total
    }
}

impl Drop for GpuMonitor {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                let _ = PdhCloseQuery(self.query);
            }
            self.query = 0;
        }
    }
}

/// Fetches a formatted PDH wildcard counter array into a reusable byte buffer.
fn fetch_counter_array(counter: isize, format: u32, buf: &mut Vec<u8>) -> Option<usize> {
    if buf.is_empty() {
        buf.resize(16 * 1024, 0);
    }

    for _ in 0..3 {
        let mut buf_size: u32 = buf.len() as u32;
        let mut item_count: u32 = 0;
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                format,
                &mut buf_size,
                &mut item_count,
                buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W,
            )
        };

        if status == PDH_MORE_DATA {
            let next = (buf_size as usize)
                .saturating_add(4096)
                .max(buf.len().saturating_mul(2));
            buf.resize(next, 0);
            continue;
        }

        if status != PDH_ERROR_SUCCESS {
            return None;
        }

        let max_items = buf.len() / size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        return Some((item_count as usize).min(max_items));
    }

    None
}

/// Extracts `(adapter_luid, engtype)` bucket from a PDH GPU Engine instance name such as
/// `pid_1234_luid_0x00000000_0x0000E12A_phys_0_eng_0_engtype_3D`.
///
/// Grouping by adapter + engine type and taking the max matches Windows Task Manager.
fn parse_engine_bucket(wide_ptr: *const u16) -> String {
    if wide_ptr.is_null() {
        return "default".to_string();
    }
    let mut len = 0usize;
    unsafe {
        while len < 512 && *wide_ptr.add(len) != 0 {
            len += 1;
        }
    }
    let slice = unsafe { core::slice::from_raw_parts(wide_ptr, len) };
    let name = String::from_utf16_lossy(slice);

    if let Some(luid_idx) = name.find("luid_") {
        return name[luid_idx..].to_string();
    }
    name
}
