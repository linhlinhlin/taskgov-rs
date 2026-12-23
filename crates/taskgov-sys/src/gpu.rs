//! GPU utilization, per-engine breakdown, and per-process GPU%/VRAM telemetry via Windows PDH.
//!
//! Uses RAII (`Drop` -> `PdhCloseQuery`), reusable scratch buffers, and zero-allocation UTF-16
//! instance parsing (`pid_<N>_luid_..._engtype_<Type>`) so 24/7 polling incurs zero handle leaks
//! and minimal steady-state heap overhead.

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
const MAX_PDH_BUFFER_BYTES: usize = 16 * 1024 * 1024;

/// Snapshot of system-wide GPU utilization, per-engine utilization, and per-PID GPU/VRAM usage.
#[derive(Debug, Clone, Default)]
pub struct GpuTelemetryRaw {
    /// Peak utilization across GPU engine types (matches Windows Task Manager semantics, 0..=100%).
    pub utilization_percent: f32,
    /// Sum of dedicated GPU memory currently in use across discrete adapters (bytes).
    pub dedicated_used_bytes: u64,
    /// Sum of shared GPU memory currently in use across integrated/discrete adapters (bytes).
    pub shared_used_bytes: u64,
    /// Per-engine-type system utilization (`3D`, `Copy`, `VideoDecode`, `Compute`, ...), top 8.
    pub engine_breakdown: Vec<(String, f32)>,
    /// Per-PID GPU utilization % (max across engines, matching Windows Task Manager).
    pub per_pid_utilization: HashMap<u32, f32>,
    /// Per-PID dedicated VRAM bytes (from `\GPU Process Memory(*)\Dedicated Usage`).
    pub per_pid_dedicated_bytes: HashMap<u32, u64>,
    /// Per-PID shared GPU memory bytes (from `\GPU Process Memory(*)\Shared Usage`).
    pub per_pid_shared_bytes: HashMap<u32, u64>,
}

/// Stateful, RAII-managed PDH query for Windows GPU Engine, Adapter Memory & Process Memory.
#[must_use = "GpuMonitor closes its PDH query handle on Drop"]
pub struct GpuMonitor {
    query: isize,
    engine_counter: isize,
    dedicated_mem_counter: isize,
    shared_mem_counter: isize,
    proc_dedicated_counter: isize,
    proc_shared_counter: isize,
    warmed_up: bool,
    engine_buf: Vec<u8>,
    memory_buf: Vec<u8>,
    /// Keyed by FNV-1a hash of `luid_..._eng_..._engtype_...` -> `(engtype_name, sum)` so dual-GPU
    /// / multi-engine hosts take the peak per physical engine instead of summing across adapters.
    engine_bucket_totals: HashMap<u64, (String, f64)>,
    /// Per-PID, per-physical-engine-bucket sum before taking max per PID.
    pid_engine_totals: HashMap<(u32, u64), f64>,
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

fn add_optional_counter(query: isize, path: &str) -> isize {
    let wide = to_wide_nul(path);
    let mut counter: isize = 0;
    let st = unsafe { PdhAddEnglishCounterW(query, wide.as_ptr(), 0, &mut counter) };
    if st == PDH_ERROR_SUCCESS {
        counter
    } else {
        0
    }
}

impl GpuMonitor {
    /// Opens a PDH query with GPU Engine, Adapter Memory, and Process Memory counters.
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
        let s1 =
            unsafe { PdhAddEnglishCounterW(query, engine_path.as_ptr(), 0, &mut engine_counter) };
        if s1 != PDH_ERROR_SUCCESS {
            unsafe {
                let _ = PdhCloseQuery(query);
            }
            return Err(SysError::Win32 {
                api: "PdhAddEnglishCounterW(GPU Engine)",
                code: s1,
            });
        }

        let dedicated_mem_counter =
            add_optional_counter(query, r"\GPU Adapter Memory(*)\Dedicated Usage");
        let shared_mem_counter =
            add_optional_counter(query, r"\GPU Adapter Memory(*)\Shared Usage");
        let proc_dedicated_counter =
            add_optional_counter(query, r"\GPU Process Memory(*)\Dedicated Usage");
        let proc_shared_counter =
            add_optional_counter(query, r"\GPU Process Memory(*)\Shared Usage");

        let mut monitor = Self {
            query,
            engine_counter,
            dedicated_mem_counter,
            shared_mem_counter,
            proc_dedicated_counter,
            proc_shared_counter,
            warmed_up: false,
            engine_buf: Vec::with_capacity(64 * 1024),
            memory_buf: Vec::with_capacity(16 * 1024),
            engine_bucket_totals: HashMap::with_capacity(32),
            pid_engine_totals: HashMap::with_capacity(64),
        };

        monitor.warmed_up = monitor.collect_raw().is_ok();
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

    /// Collects system GPU%, per-engine breakdown, adapter VRAM, and per-PID GPU%/VRAM usage.
    pub fn sample(&mut self) -> SysResult<GpuTelemetryRaw> {
        self.collect_raw()?;

        let (utilization_percent, engine_breakdown, per_pid_utilization) = if self.warmed_up {
            self.read_gpu_engines()
        } else {
            self.warmed_up = true;
            (0.0, Vec::new(), HashMap::new())
        };

        let dedicated_used_bytes = if self.dedicated_mem_counter != 0 {
            self.read_memory_sum(self.dedicated_mem_counter)
        } else {
            0
        };
        let shared_used_bytes = if self.shared_mem_counter != 0 {
            self.read_memory_sum(self.shared_mem_counter)
        } else {
            0
        };
        let per_pid_dedicated_bytes = if self.proc_dedicated_counter != 0 {
            self.read_per_pid_memory(self.proc_dedicated_counter)
        } else {
            HashMap::new()
        };
        let per_pid_shared_bytes = if self.proc_shared_counter != 0 {
            self.read_per_pid_memory(self.proc_shared_counter)
        } else {
            HashMap::new()
        };

        Ok(GpuTelemetryRaw {
            utilization_percent,
            dedicated_used_bytes,
            shared_used_bytes,
            engine_breakdown,
            per_pid_utilization,
            per_pid_dedicated_bytes,
            per_pid_shared_bytes,
        })
    }

    fn read_gpu_engines(&mut self) -> (f32, Vec<(String, f32)>, HashMap<u32, f32>) {
        let item_count =
            match fetch_counter_array(self.engine_counter, PDH_FMT_DOUBLE, &mut self.engine_buf) {
                Some(n) => n,
                None => return (0.0, Vec::new(), HashMap::new()),
            };

        self.engine_bucket_totals.clear();
        self.pid_engine_totals.clear();

        let items_ptr = self.engine_buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W;
        for i in 0..item_count {
            let item = unsafe { core::ptr::read_unaligned(items_ptr.add(i)) };
            let cstatus = item.FmtValue.CStatus;
            if cstatus != PDH_CSTATUS_VALID_DATA && cstatus != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            let val = unsafe { item.FmtValue.Anonymous.doubleValue };
            if !val.is_finite() || val <= 0.0 {
                continue;
            }
            let wide = wide_slice(item.szName);
            let parsed = parse_engine_instance(wide);
            if let Some((_, sum)) = self.engine_bucket_totals.get_mut(&parsed.bucket_hash) {
                *sum += val;
            } else {
                let mut name_buf = [0u8; 32];
                let nlen = ascii_from_wide(parsed.engtype_slice, &mut name_buf);
                let eng_name = core::str::from_utf8(&name_buf[..nlen])
                    .unwrap_or("")
                    .to_string();
                self.engine_bucket_totals
                    .insert(parsed.bucket_hash, (eng_name, val));
            }
            if let Some(pid) = parsed.pid {
                *self
                    .pid_engine_totals
                    .entry((pid, parsed.bucket_hash))
                    .or_insert(0.0) += val;
            }
        }

        let mut max_util = 0.0_f64;
        let mut by_engtype: HashMap<&str, f64> = HashMap::with_capacity(8);
        for (eng_name, val) in self.engine_bucket_totals.values() {
            let v = *val;
            if v > max_util {
                max_util = v;
            }
            if !eng_name.is_empty() {
                let entry = by_engtype.entry(eng_name.as_str()).or_insert(0.0);
                if v > *entry {
                    *entry = v;
                }
            }
        }
        let max_util = max_util.clamp(0.0, 100.0) as f32;

        let mut engine_breakdown: Vec<(String, f32)> = by_engtype
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.clamp(0.0, 100.0) as f32))
            .collect();
        engine_breakdown.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        engine_breakdown.truncate(8);

        let mut per_pid: HashMap<u32, f32> = HashMap::with_capacity(self.pid_engine_totals.len());
        for (&(pid, _), &val) in &self.pid_engine_totals {
            let clamped = val.clamp(0.0, 100.0) as f32;
            let entry = per_pid.entry(pid).or_insert(0.0);
            if clamped > *entry {
                *entry = clamped;
            }
        }

        (max_util, engine_breakdown, per_pid)
    }

    fn read_memory_sum(&mut self, counter: isize) -> u64 {
        let item_count = match fetch_counter_array(counter, PDH_FMT_LARGE, &mut self.memory_buf) {
            Some(n) => n,
            None => return 0,
        };

        let mut total: u64 = 0;
        let items_ptr = self.memory_buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W;
        for i in 0..item_count {
            let item = unsafe { core::ptr::read_unaligned(items_ptr.add(i)) };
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

    fn read_per_pid_memory(&mut self, counter: isize) -> HashMap<u32, u64> {
        let item_count = match fetch_counter_array(counter, PDH_FMT_LARGE, &mut self.memory_buf) {
            Some(n) => n,
            None => return HashMap::new(),
        };
        let mut by_pid: HashMap<u32, u64> = HashMap::with_capacity(item_count.min(128));
        let items_ptr = self.memory_buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W;
        for i in 0..item_count {
            let item = unsafe { core::ptr::read_unaligned(items_ptr.add(i)) };
            let cstatus = item.FmtValue.CStatus;
            if cstatus != PDH_CSTATUS_VALID_DATA && cstatus != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            let val = unsafe { item.FmtValue.Anonymous.largeValue };
            if val <= 0 {
                continue;
            }
            let wide = wide_slice(item.szName);
            if let Some(pid) = parse_pid_prefix(wide) {
                let entry = by_pid.entry(pid).or_insert(0);
                *entry = entry.saturating_add(val as u64);
            }
        }
        by_pid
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

/// Fetches a formatted PDH wildcard counter array into a tightly-sized reusable byte buffer.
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
            let next = if (buf_size as usize) > buf.len() {
                (buf_size as usize).saturating_add(4096)
            } else {
                buf.len().saturating_add(16 * 1024)
            };
            if next > MAX_PDH_BUFFER_BYTES {
                return None;
            }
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

fn wide_slice<'a>(wide_ptr: *const u16) -> &'a [u16] {
    if wide_ptr.is_null() {
        return &[];
    }
    let mut len = 0usize;
    unsafe {
        while len < 512 && *wide_ptr.add(len) != 0 {
            len += 1;
        }
        core::slice::from_raw_parts(wide_ptr, len)
    }
}

fn fnv1a_wide(slice: &[u16]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &u in slice {
        h ^= u as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn find_ascii_needle(hay: &[u16], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (0..=(hay.len() - needle.len())).find(|&i| {
        needle
            .iter()
            .enumerate()
            .all(|(j, &b)| hay[i + j] == b as u16)
    })
}

fn parse_pid_prefix(wide: &[u16]) -> Option<u32> {
    // Matches `pid_1234_...`
    if wide.len() < 5
        || wide[0] != b'p' as u16
        || wide[1] != b'i' as u16
        || wide[2] != b'd' as u16
        || wide[3] != b'_' as u16
    {
        return None;
    }
    let mut pid: u32 = 0;
    let mut digits = 0usize;
    for &ch in &wide[4..] {
        if (b'0' as u16..=b'9' as u16).contains(&ch) {
            pid = pid
                .checked_mul(10)?
                .checked_add((ch - b'0' as u16) as u32)?;
            digits += 1;
        } else {
            break;
        }
    }
    if digits > 0 {
        Some(pid)
    } else {
        None
    }
}

struct ParsedEngineInstance<'a> {
    pid: Option<u32>,
    bucket_hash: u64,
    engtype_slice: &'a [u16],
}

fn parse_engine_instance(wide: &[u16]) -> ParsedEngineInstance<'_> {
    let pid = parse_pid_prefix(wide);
    let bucket_slice = match find_ascii_needle(wide, b"luid_") {
        Some(idx) => &wide[idx..],
        None => wide,
    };
    let engtype_slice = match find_ascii_needle(wide, b"engtype_") {
        Some(idx) => &wide[(idx + 8)..],
        None => &[],
    };
    ParsedEngineInstance {
        pid,
        bucket_hash: fnv1a_wide(bucket_slice),
        engtype_slice,
    }
}

fn ascii_from_wide(src: &[u16], dst: &mut [u8]) -> usize {
    let mut n = 0usize;
    for &u in src {
        if n >= dst.len() {
            break;
        }
        if (0x20..=0x7E).contains(&u) {
            dst[n] = u as u8;
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pdh_gpu_engine_instance_zero_alloc() {
        let wide: Vec<u16> = "pid_4216_luid_0x00000000_0x0000E12A_phys_0_eng_0_engtype_3D"
            .encode_utf16()
            .collect();
        let p = parse_engine_instance(&wide);
        assert_eq!(p.pid, Some(4216));
        let mut buf = [0u8; 32];
        let n = ascii_from_wide(p.engtype_slice, &mut buf);
        assert_eq!(&buf[..n], b"3D");
    }
}
