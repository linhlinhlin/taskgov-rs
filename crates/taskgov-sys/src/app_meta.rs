//! Native Windows application metadata, per-logical-core CPU counters, system uptime,
//! zero-`shell32.dll` `.exe` icon extraction (`PrivateExtractIconsW`), safe Explorer file reveal,
//! and Zero-TOCTOU verified `TerminateProcess` with `IsProcessCritical` BSOD barrier.
//!
//! All Win32 handles (`HICON`, `HBITMAP`, `HDC`) are wrapped in RAII `Drop` guards so every call
//! guarantees strictly `0` leaked GDI/User objects even across 24/7 operation.

use core::ffi::c_void;
use core::mem::{size_of, zeroed};
use core::ptr;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows_sys::Win32::System::SystemInformation::{GetTickCount64, GetWindowsDirectoryW};
use windows_sys::Win32::System::Threading::{
    IsProcessCritical, TerminateProcess, PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

use crate::actuator::VerifiedProcessHandle;
use crate::nt_types::{
    NtQuerySystemInformation, SystemProcessorPerformanceInformation, STATUS_SUCCESS,
    SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION_CLASS,
};
use crate::{SysError, SysResult};

const MAX_LOGICAL_CORES: usize = 256;
const MAX_VERSION_INFO_BYTES: u32 = 256 * 1024;
const MAX_ICON_SRC_DIM: i32 = 256;

#[link(name = "user32")]
extern "system" {
    fn PrivateExtractIconsW(
        sz_file_name: *const u16,
        n_icon_index: i32,
        cx_icon: i32,
        cy_icon: i32,
        phicon: *mut HICON,
        piconid: *mut u32,
        n_icons: u32,
        flags: u32,
    ) -> u32;
}

struct OwnedHicon(HICON);
impl Drop for OwnedHicon {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DestroyIcon(self.0);
            }
        }
    }
}

struct OwnedBmp(HBITMAP);
impl Drop for OwnedBmp {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = DeleteObject(self.0 as HGDIOBJ);
            }
        }
    }
}

struct OwnedScreenDc(HDC);
impl Drop for OwnedScreenDc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = ReleaseDC(ptr::null_mut(), self.0);
            }
        }
    }
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

/// Validates that `s` is a strict local drive-letter file path (`C:\...`) with no control
/// characters, embedded quotes, UNC prefix, device prefix, or trailing directory separator.
pub(crate) fn is_strict_local_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 4 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return false;
    }
    if s.ends_with('\\') || s.contains('"') || s.chars().any(char::is_control) {
        return false;
    }
    true
}

/// Safely bounds-checks a raw pointer returned by `VerQueryValueW` against the owning `buf`
/// without any alignment assumption or out-of-bounds read.
fn slice_within_buf(buf: &[u8], ptr: *const c_void, byte_len: usize) -> Option<&[u8]> {
    if ptr.is_null() {
        return None;
    }
    let base = buf.as_ptr() as usize;
    let addr = ptr as usize;
    let offset = addr.checked_sub(base)?;
    let end = offset.checked_add(byte_len)?;
    if end > buf.len() {
        return None;
    }
    Some(&buf[offset..end])
}

fn query_bitmap_dims(hbmp: HBITMAP) -> Option<(i32, i32)> {
    if hbmp.is_null() {
        return None;
    }
    let mut bm: BITMAP = unsafe { zeroed() };
    let got = unsafe {
        GetObjectW(
            hbmp as HGDIOBJ,
            size_of::<BITMAP>() as i32,
            (&mut bm as *mut BITMAP).cast::<c_void>(),
        )
    };
    if got < size_of::<BITMAP>() as i32 {
        return None;
    }
    let bw = bm.bmWidth;
    let bh = bm.bmHeight.checked_abs()?;
    if !(1..=MAX_ICON_SRC_DIM).contains(&bw) || !(1..=MAX_ICON_SRC_DIM).contains(&bh) {
        return None;
    }
    Some((bw, bh))
}

fn fresh_top_down_bmi(w: i32, h: i32) -> BITMAPINFO {
    let mut bmi: BITMAPINFO = unsafe { zeroed() };
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // top-down row order
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    bmi
}

/// Bilinearly resamples a straight-alpha `sw × sh` `0xAA_RR_GG_BB` icon buffer into an exact
/// `dst_sz × dst_sz` square buffer using premultiplied alpha interpolation to prevent dark halos.
fn resample_rgba_square(src: &[u32], sw: usize, sh: usize, dst_sz: usize) -> Vec<u32> {
    if sw == dst_sz && sh == dst_sz && src.len() == sw * sh {
        return src.to_vec();
    }
    let mut out = vec![0u32; dst_sz * dst_sz];
    let scale_x = sw as f32 / dst_sz as f32;
    let scale_y = sh as f32 / dst_sz as f32;

    for dy in 0..dst_sz {
        let fy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = fy - y0 as f32;
        for dx in 0..dst_sz {
            let fx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = fx - x0 as f32;

            let weights = [
                ((1.0 - tx) * (1.0 - ty), src[y0 * sw + x0]),
                (tx * (1.0 - ty), src[y0 * sw + x1]),
                ((1.0 - tx) * ty, src[y1 * sw + x0]),
                (tx * ty, src[y1 * sw + x1]),
            ];
            let mut a_sum = 0.0f32;
            let mut r_sum = 0.0f32;
            let mut g_sum = 0.0f32;
            let mut b_sum = 0.0f32;
            for (w, px) in weights {
                let a = ((px >> 24) & 0xFF) as f32 / 255.0;
                let r = ((px >> 16) & 0xFF) as f32;
                let g = ((px >> 8) & 0xFF) as f32;
                let b = (px & 0xFF) as f32;
                a_sum += w * a;
                r_sum += w * a * r;
                g_sum += w * a * g;
                b_sum += w * a * b;
            }
            let out_px = if a_sum <= 1e-4 {
                0
            } else {
                let a8 = (a_sum * 255.0).round().clamp(0.0, 255.0) as u32;
                let r8 = (r_sum / a_sum).round().clamp(0.0, 255.0) as u32;
                let g8 = (g_sum / a_sum).round().clamp(0.0, 255.0) as u32;
                let b8 = (b_sum / a_sum).round().clamp(0.0, 255.0) as u32;
                (a8 << 24) | (r8 << 16) | (g8 << 8) | b8
            };
            out[dy * dst_sz + dx] = out_px;
        }
    }
    out
}

/// Cumulative 100-nanosecond counters for one logical processor core.
#[derive(Debug, Clone, Copy, Default)]
pub struct CoreTimesRaw {
    pub idle_100ns: u64,
    pub kernel_100ns: u64,
    pub user_100ns: u64,
}

/// Outcome of a Zero-TOCTOU verified non-Realtime, non-Critical process termination attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminateOutcome {
    Terminated,
    ProtectedRealtime,
    ProtectedCritical,
}

/// Queries cumulative per-logical-core CPU times via `NtQuerySystemInformation(8)` (`ntdll.dll`).
pub fn query_per_core_times(expected_cores: usize) -> SysResult<Vec<CoreTimesRaw>> {
    let count = expected_cores.clamp(1, MAX_LOGICAL_CORES);
    let mut raw = vec![
        SystemProcessorPerformanceInformation {
            idle_time: 0,
            kernel_time: 0,
            user_time: 0,
            dpc_time: 0,
            interrupt_time: 0,
            interrupt_count: 0,
            reserved: 0,
        };
        count
    ];
    let buf_bytes = (count * size_of::<SystemProcessorPerformanceInformation>()) as u32;
    let mut ret_len: u32 = 0;
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION_CLASS,
            raw.as_mut_ptr().cast::<c_void>(),
            buf_bytes,
            &mut ret_len,
        )
    };
    if status != STATUS_SUCCESS {
        return Err(SysError::NtStatus {
            api: "NtQuerySystemInformation(SystemProcessorPerformanceInformation)",
            status,
        });
    }
    let valid_n =
        ((ret_len as usize) / size_of::<SystemProcessorPerformanceInformation>()).min(count);
    let mut out = Vec::with_capacity(valid_n);
    for item in &raw[..valid_n] {
        out.push(CoreTimesRaw {
            idle_100ns: item.idle_time.max(0) as u64,
            kernel_100ns: item.kernel_time.max(0) as u64,
            user_100ns: item.user_time.max(0) as u64,
        });
    }
    Ok(out)
}

/// Returns total Windows uptime since boot in whole seconds via `GetTickCount64`.
pub fn query_system_uptime_secs() -> u64 {
    unsafe { GetTickCount64() / 1_000 }
}

/// Extracts the primary native application icon from a local Windows executable (`path`) via
/// `user32.dll::PrivateExtractIconsW` (avoiding `shell32.dll` RSS bloat and blocking UNC I/O)
/// and returns an exact top-down `size × size` (`16..=48`) straight-alpha `0xAA_RR_GG_BB` buffer.
///
/// Queries actual `BITMAP` dimensions via `GetObjectW` before every `GetDIBits` call and
/// deterministically destroys all `HICON`, `HBITMAP`, and `HDC` objects before returning.
pub fn extract_exe_icon_rgba(path: &str, size: u32) -> Option<Vec<u32>> {
    let sz = size.clamp(16, 48) as i32;
    if !is_strict_local_drive_path(path) {
        return None;
    }
    let wide = to_wide_nul(path);
    let mut raw_icon: HICON = ptr::null_mut();
    let mut icon_id: u32 = 0;
    let extracted = unsafe {
        PrivateExtractIconsW(wide.as_ptr(), 0, sz, sz, &mut raw_icon, &mut icon_id, 1, 0)
    };
    if extracted == 0 || extracted == u32::MAX || raw_icon.is_null() {
        return None;
    }
    let _icon_guard = OwnedHicon(raw_icon);

    let mut info: ICONINFO = unsafe { zeroed() };
    if unsafe { GetIconInfo(raw_icon, &mut info) } == 0 {
        return None;
    }
    let color_bmp = OwnedBmp(info.hbmColor);
    let mask_bmp = OwnedBmp(info.hbmMask);

    let (bw, bh) = query_bitmap_dims(color_bmp.0)?;
    let raw_dc = unsafe { GetDC(ptr::null_mut()) };
    if raw_dc.is_null() {
        return None;
    }
    let screen_dc = OwnedScreenDc(raw_dc);

    let src_count = (bw as usize).checked_mul(bh as usize)?;
    let mut color_bmi = fresh_top_down_bmi(bw, bh);
    let mut pixels = vec![0u32; src_count];
    let lines = unsafe {
        GetDIBits(
            screen_dc.0,
            color_bmp.0,
            0,
            bh as u32,
            pixels.as_mut_ptr().cast::<c_void>(),
            &mut color_bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines != bh {
        return None;
    }

    let has_alpha = pixels.iter().any(|&p| (p >> 24) != 0);
    if !has_alpha {
        let mut applied_mask = false;
        if let Some((mbw, mbh)) = query_bitmap_dims(mask_bmp.0) {
            if mbw == bw && mbh >= bh {
                if let Some(mask_count) = (mbw as usize).checked_mul(mbh as usize) {
                    let mut mask = vec![0u32; mask_count];
                    let mut mask_bmi = fresh_top_down_bmi(mbw, mbh);
                    let ml = unsafe {
                        GetDIBits(
                            screen_dc.0,
                            mask_bmp.0,
                            0,
                            mbh as u32,
                            mask.as_mut_ptr().cast::<c_void>(),
                            &mut mask_bmi,
                            DIB_RGB_COLORS,
                        )
                    };
                    if ml == mbh {
                        for (px, &m) in pixels.iter_mut().zip(mask[..src_count].iter()) {
                            // White mask pixel => transparent; black mask pixel => opaque.
                            if (m & 0x00FF_FFFF) == 0 {
                                *px |= 0xFF00_0000;
                            } else {
                                *px = 0;
                            }
                        }
                        applied_mask = true;
                    }
                }
            }
        }
        if !applied_mask {
            for px in &mut pixels {
                *px |= 0xFF00_0000;
            }
        }
    }

    let out = if bw == sz && bh == sz {
        pixels
    } else {
        resample_rgba_square(&pixels, bw as usize, bh as usize, sz as usize)
    };

    // Reject completely empty transparent images so callers cleanly fall back to geometric badges.
    if !out.iter().any(|&p| (p >> 24) > 8) {
        return None;
    }
    Some(out)
}

/// Reads the localized PE `FileDescription` string (e.g. `"Google Chrome"`, `"Visual Studio Code"`)
/// from a local executable's version resource. Rejects UNC/non-local paths and decodes all
/// version-resource buffers via bounds-checked unaligned little-endian reads.
pub fn query_exe_file_description(path: &str) -> Option<String> {
    if !is_strict_local_drive_path(path) {
        return None;
    }
    let wide = to_wide_nul(path);
    let mut handle: u32 = 0;
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle) };
    if size == 0 || size > MAX_VERSION_INFO_BYTES {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    if unsafe { GetFileVersionInfoW(wide.as_ptr(), 0, size, buf.as_mut_ptr().cast()) } == 0 {
        return None;
    }

    // Query VarFileInfo\Translation table first to pick the exact language/codepage pair.
    let trans_q = to_wide_nul(r"\VarFileInfo\Translation");
    let mut trans_ptr: *mut c_void = ptr::null_mut();
    let mut trans_len: u32 = 0;
    let mut pairs: Vec<(u16, u16)> = Vec::with_capacity(6);
    if unsafe {
        VerQueryValueW(
            buf.as_ptr().cast(),
            trans_q.as_ptr(),
            &mut trans_ptr,
            &mut trans_len,
        )
    } != 0
        && trans_len >= 4
    {
        let n = ((trans_len as usize) / 4).min(4);
        if let Some(bytes) = slice_within_buf(&buf, trans_ptr, n * 4) {
            for chunk in bytes.chunks_exact(4) {
                let lang = u16::from_le_bytes([chunk[0], chunk[1]]);
                let cp = u16::from_le_bytes([chunk[2], chunk[3]]);
                pairs.push((lang, cp));
            }
        }
    }
    pairs.push((0x0409, 0x04B0)); // US English Unicode fallback
    pairs.push((0x0409, 0x04E4)); // US English Windows-1252 fallback

    for (lang, cp) in pairs {
        let sub = to_wide_nul(&format!(
            r"\StringFileInfo\{lang:04x}{cp:04x}\FileDescription"
        ));
        let mut val_ptr: *mut c_void = ptr::null_mut();
        let mut val_len: u32 = 0;
        if unsafe {
            VerQueryValueW(
                buf.as_ptr().cast(),
                sub.as_ptr(),
                &mut val_ptr,
                &mut val_len,
            )
        } != 0
            && val_len >= 1
        {
            if let Some(byte_len) = (val_len as usize).checked_mul(2) {
                if let Some(bytes) = slice_within_buf(&buf, val_ptr, byte_len) {
                    let mut utf16 = Vec::with_capacity(val_len as usize);
                    for chunk in bytes.chunks_exact(2) {
                        let w = u16::from_le_bytes([chunk[0], chunk[1]]);
                        if w == 0 {
                            break;
                        }
                        utf16.push(w);
                    }
                    let desc = String::from_utf16_lossy(&utf16).trim().to_string();
                    if !desc.is_empty() {
                        return Some(desc);
                    }
                }
            }
        }
    }
    None
}

/// Validates that `path` points to an existing local drive-letter file (rejecting UNC shares,
/// `\\?\UNC\...`, `\\?\Volume{...}`, control characters, and quote injection both before and
/// after symlink canonicalization) and normalizes it for Windows Explorer.
pub fn validate_explorer_target_path(path: &str) -> Result<String, String> {
    if !is_strict_local_drive_path(path) {
        return Err("refusing non-local or unsafe path".into());
    }
    let p = Path::new(path);
    if !p.is_file() {
        return Err("executable file does not exist on disk".into());
    }
    let canon =
        std::fs::canonicalize(p).map_err(|e| format!("failed to canonicalize path: {e}"))?;
    let s = canon.to_string_lossy();
    let lower = s.to_ascii_lowercase();
    if lower.starts_with(r"\\?\unc\") || lower.starts_with(r"\\?\volume{") {
        return Err("refusing non-local or volume path".into());
    }
    let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
    if !is_strict_local_drive_path(stripped) {
        return Err("refusing non-local or unsafe path".into());
    }
    Ok(stripped.to_string())
}

fn resolve_system_explorer_exe() -> Result<String, String> {
    let mut buf = [0u16; 260];
    let len = unsafe { GetWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        return Err("failed to resolve Windows SystemRoot".into());
    }
    let win_dir = String::from_utf16_lossy(&buf[..len]);
    let candidate = format!(r"{}\explorer.exe", win_dir.trim_end_matches('\\'));
    if !is_strict_local_drive_path(&candidate) || !Path::new(&candidate).is_file() {
        return Err("Windows Explorer binary not found in SystemRoot".into());
    }
    Ok(candidate)
}

/// Safely reveals an existing local executable in Windows Explorer using the canonical
/// `%SystemRoot%\explorer.exe /select,"<path>"` binary directly (never `cmd.exe`, never CWD).
pub fn open_file_location(path: &str) -> Result<(), String> {
    let clean = validate_explorer_target_path(path)?;
    let explorer = resolve_system_explorer_exe()?;
    Command::new(explorer)
        .raw_arg(format!("/select,\"{clean}\""))
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to open Explorer: {e}"))
}

/// Opens `(pid, expected_creation_time_100ns)` with Zero-TOCTOU verification, enforces fail-closed
/// kernel/self/non-positive-timestamp/`Realtime`/`IsProcessCritical` BSOD guards directly on the
/// verified handle, and terminates the process cleanly via `TerminateProcess`.
pub fn terminate_verified_process_non_realtime(
    pid: u32,
    expected_creation_time_100ns: i64,
) -> SysResult<TerminateOutcome> {
    if expected_creation_time_100ns <= 0 {
        return Err(SysError::IdentityMismatch {
            pid,
            expected_creation_time: expected_creation_time_100ns,
            actual_creation_time: 0,
        });
    }
    if pid <= 4 || pid == std::process::id() {
        return Ok(TerminateOutcome::ProtectedCritical);
    }
    let handle =
        VerifiedProcessHandle::open_verified(pid, expected_creation_time_100ns, PROCESS_TERMINATE)?;
    if handle.is_realtime()? {
        return Ok(TerminateOutcome::ProtectedRealtime);
    }
    let mut is_critical: i32 = 0;
    let crit_ok = unsafe { IsProcessCritical(handle.raw_handle(), &mut is_critical) };
    if crit_ok == 0 || is_critical != 0 {
        return Ok(TerminateOutcome::ProtectedCritical);
    }
    let ok = unsafe { TerminateProcess(handle.raw_handle(), 1) };
    if ok == 0 {
        return Err(SysError::Win32 {
            api: "TerminateProcess",
            code: unsafe { GetLastError() },
        });
    }
    Ok(TerminateOutcome::Terminated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_gui::current_gdi_object_count;
    use std::process::Stdio;

    #[test]
    fn per_core_cpu_times_and_uptime_are_valid() {
        let cores = query_per_core_times(64).expect("query per-core CPU times");
        assert!(!cores.is_empty(), "must detect at least one logical core");
        assert!(
            cores.iter().any(|c| c.kernel_100ns > 0 || c.idle_100ns > 0),
            "cumulative kernel/idle ticks must be non-zero"
        );
        assert!(
            query_system_uptime_secs() > 0,
            "system uptime must be positive"
        );
    }

    #[test]
    fn slice_within_buf_rejects_out_of_bounds_and_allows_unaligned_reads() {
        let buf = vec![0x01u8, 0x34, 0x12, 0x78, 0x56, 0x00];
        let unaligned_ptr = unsafe { buf.as_ptr().add(1) }.cast::<c_void>();
        let got = slice_within_buf(&buf, unaligned_ptr, 4).expect("valid slice");
        assert_eq!(u16::from_le_bytes([got[0], got[1]]), 0x1234);
        assert_eq!(u16::from_le_bytes([got[2], got[3]]), 0x5678);
        assert!(slice_within_buf(&buf, unaligned_ptr, 6).is_none());
        assert!(slice_within_buf(&buf, ptr::null(), 2).is_none());
    }

    #[test]
    fn private_extract_icons_has_zero_gdi_handle_leak_and_exact_square_size() {
        let _lock = crate::GDI_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let explorer = r"C:\Windows\explorer.exe";
        if !Path::new(explorer).is_file() {
            return;
        }
        // Test clamping at 16 and 24 (including non-standard request 12 clamped to 16).
        let first = extract_exe_icon_rgba(explorer, 12).expect("explorer icon pixels");
        assert_eq!(first.len(), 16 * 16);
        let px24 = extract_exe_icon_rgba(explorer, 24).expect("24x24 icon");
        assert_eq!(px24.len(), 24 * 24);
        // Reject UNC paths immediately without hitting the network.
        assert!(extract_exe_icon_rgba(r"\\server\share\app.exe", 16).is_none());
        assert!(query_exe_file_description(r"\\server\share\app.exe").is_none());

        let gdi_before = current_gdi_object_count();
        for _ in 0..16 {
            let px = extract_exe_icon_rgba(explorer, 16).expect("icon");
            assert_eq!(px.len(), 256);
        }
        let gdi_after = current_gdi_object_count();
        assert_eq!(
            gdi_before, gdi_after,
            "PrivateExtractIconsW leaked GDI objects: before={gdi_before} after={gdi_after}"
        );
    }

    #[test]
    fn explorer_path_validator_blocks_injection_unc_volume_and_control_chars() {
        assert!(validate_explorer_target_path("").is_err());
        assert!(validate_explorer_target_path(r#"C:\Windows\explorer.exe" /e"#).is_err());
        assert!(validate_explorer_target_path(r"\\server\share\foo.exe").is_err());
        assert!(validate_explorer_target_path(r"\\?\UNC\server\share\foo.exe").is_err());
        assert!(validate_explorer_target_path(r"\\?\Volume{1234}\foo.exe").is_err());
        assert!(validate_explorer_target_path("C:\\Windows\\explorer.exe\t").is_err());
        assert!(validate_explorer_target_path("C:\\nonexistent\\foo.exe").is_err());
        if Path::new(r"C:\Windows\explorer.exe").is_file() {
            let ok = validate_explorer_target_path(r"C:\Windows\explorer.exe").expect("valid");
            assert!(!ok.starts_with(r"\\?\"));
            assert!(ok.to_ascii_lowercase().ends_with("explorer.exe"));
            let sys_exp = resolve_system_explorer_exe().expect("systemroot explorer");
            assert!(sys_exp.to_ascii_lowercase().ends_with(r"\explorer.exe"));
        }
    }

    #[test]
    fn terminate_verified_process_enforces_kernel_self_timestamp_and_identity_guards() {
        let my_pid = std::process::id();
        let real_ct = crate::query_process_creation_time(my_pid).expect("ct");
        assert!(matches!(
            terminate_verified_process_non_realtime(my_pid, 0),
            Err(SysError::IdentityMismatch { .. })
        ));
        assert!(matches!(
            terminate_verified_process_non_realtime(999_999, -42),
            Err(SysError::IdentityMismatch { .. })
        ));
        assert_eq!(
            terminate_verified_process_non_realtime(0, 1).expect("pid 0 protected"),
            TerminateOutcome::ProtectedCritical
        );
        assert_eq!(
            terminate_verified_process_non_realtime(4, 1).expect("pid 4 protected"),
            TerminateOutcome::ProtectedCritical
        );
        assert_eq!(
            terminate_verified_process_non_realtime(my_pid, real_ct).expect("self protected"),
            TerminateOutcome::ProtectedCritical
        );

        // Spawn an isolated disposable child to verify wrong creation_time fails and exact terminates.
        let ping = r"C:\Windows\System32\ping.exe";
        if Path::new(ping).is_file() {
            let mut child = Command::new(ping)
                .args(["-n", "10", "127.0.0.1"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn disposable test child");
            let cpid = child.id();
            let cct = crate::query_process_creation_time(cpid).expect("child ct");
            let err = terminate_verified_process_non_realtime(cpid, cct.wrapping_add(1))
                .expect_err("must reject wrong creation_time on live child");
            assert!(matches!(err, SysError::IdentityMismatch { .. }));
            let term = terminate_verified_process_non_realtime(cpid, cct)
                .expect("terminate verified child");
            assert_eq!(term, TerminateOutcome::Terminated);
            let _ = child.wait();
        }
    }
}
