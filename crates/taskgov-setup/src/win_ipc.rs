//! Bounded Win32 Named Pipe client (`OVERLAPPED` hard timeout + `WaitNamedPipeW` retry +
//! synchronous `CancelIoEx` / `GetOverlappedResult(..., TRUE)` teardown), `WM_SETTINGCHANGE`
//! broadcast, and Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) supervisor wrapper.
//!
//! All Win32 FFI handles are wrapped in RAII `OwnedHandle` guards with deterministic `CloseHandle`.

use core::mem::{size_of, zeroed};
use core::ptr;
use std::fs::OpenOptions;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_IO_PENDING, ERROR_PIPE_BUSY, GENERIC_READ, GENERIC_WRITE,
    HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

use crate::ps_helpers::{validate_local_pipe_name, CREATE_NO_WINDOW};

const MAX_PIPE_RESP_BYTES: usize = 64 * 1024;

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

/// Broadcasts `WM_SETTINGCHANGE` (`"Environment"`) so Explorer and newly launched shells
/// immediately observe User `PATH` registry updates without relogging.
pub(crate) fn broadcast_environment_change() {
    let env_wide = to_wide_nul("Environment");
    let mut result: usize = 0;
    unsafe {
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            env_wide.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            1_000,
            &mut result,
        );
    }
}

fn pipe_exchange_bounded(pipe_name: &str, payload: &[u8], timeout_ms: u32) -> Option<String> {
    if validate_local_pipe_name(pipe_name).is_err() {
        return None;
    }
    let wide = to_wide_nul(pipe_name);
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(50) as u64);

    let pipe = loop {
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                ptr::null_mut(),
            )
        };
        if !raw.is_null() && raw != INVALID_HANDLE_VALUE {
            break OwnedHandle(raw);
        }
        let err = unsafe { GetLastError() };
        if err != ERROR_PIPE_BUSY {
            return None;
        }
        let remain = deadline.checked_duration_since(Instant::now())?;
        let wait_ms = remain.as_millis().clamp(1, u32::MAX as u128) as u32;
        let _ = unsafe { WaitNamedPipeW(wide.as_ptr(), wait_ms) };
    };

    let ev = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if ev.is_null() {
        return None;
    }
    let event = OwnedHandle(ev);

    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload);
    write_all_overlapped(pipe.0, event.0, &frame, deadline)?;

    let mut hdr = [0u8; 4];
    read_exact_overlapped(pipe.0, event.0, &mut hdr, deadline)?;
    let len = u32::from_le_bytes(hdr) as usize;
    if len == 0 || len > MAX_PIPE_RESP_BYTES {
        return None;
    }
    let mut body = vec![0u8; len];
    read_exact_overlapped(pipe.0, event.0, &mut body, deadline)?;
    Some(String::from_utf8_lossy(&body).into_owned())
}

/// Completes or safely cancels an in-flight `OVERLAPPED` I/O operation.
///
/// Always awaits `GetOverlappedResult(..., TRUE)` after `CancelIoEx` so the kernel (`NPFS.SYS`)
/// releases the IRP BEFORE the caller's stack-allocated `OVERLAPPED` and I/O buffer are dropped.
fn await_overlapped(
    pipe: HANDLE,
    event: HANDLE,
    ov: &mut OVERLAPPED,
    ok: i32,
    remain: Duration,
) -> Option<u32> {
    let mut transferred = 0u32;
    if ok != 0 {
        if unsafe { GetOverlappedResult(pipe, ov, &mut transferred, 0) } == 0 {
            return None;
        }
        return Some(transferred);
    }

    if unsafe { GetLastError() } != ERROR_IO_PENDING {
        return None;
    }

    let wait_ms = remain.as_millis().clamp(1, u32::MAX as u128) as u32;
    if unsafe { WaitForSingleObject(event, wait_ms) } != WAIT_OBJECT_0 {
        // Cancel the IRP AND synchronously wait until kernel completion before returning so
        // `&mut ov` and the caller's buffer can never suffer stack/heap UAF.
        let mut ignored = 0u32;
        unsafe {
            let _ = CancelIoEx(pipe, ov);
            let _ = GetOverlappedResult(pipe, ov, &mut ignored, 1);
        }
        return None;
    }

    if unsafe { GetOverlappedResult(pipe, ov, &mut transferred, 0) } == 0 {
        return None;
    }
    Some(transferred)
}

fn write_all_overlapped(
    pipe: HANDLE,
    event: HANDLE,
    mut data: &[u8],
    deadline: Instant,
) -> Option<()> {
    while !data.is_empty() {
        let remain = deadline.checked_duration_since(Instant::now())?;
        unsafe {
            let _ = ResetEvent(event);
        }
        let mut ov: OVERLAPPED = unsafe { zeroed() };
        ov.hEvent = event;
        let ok = unsafe {
            WriteFile(
                pipe,
                data.as_ptr(),
                data.len().min(u32::MAX as usize) as u32,
                ptr::null_mut(),
                &mut ov,
            )
        };
        let written = await_overlapped(pipe, event, &mut ov, ok, remain)?;
        if written == 0 {
            return None;
        }
        data = &data[written as usize..];
    }
    Some(())
}

fn read_exact_overlapped(
    pipe: HANDLE,
    event: HANDLE,
    buf: &mut [u8],
    deadline: Instant,
) -> Option<()> {
    let mut off = 0usize;
    while off < buf.len() {
        let remain = deadline.checked_duration_since(Instant::now())?;
        unsafe {
            let _ = ResetEvent(event);
        }
        let mut ov: OVERLAPPED = unsafe { zeroed() };
        ov.hEvent = event;
        let ok = unsafe {
            ReadFile(
                pipe,
                buf[off..].as_mut_ptr(),
                (buf.len() - off).min(u32::MAX as usize) as u32,
                ptr::null_mut(),
                &mut ov,
            )
        };
        let got = await_overlapped(pipe, event, &mut ov, ok, remain)?;
        if got == 0 {
            return None;
        }
        off += got as usize;
    }
    Some(())
}

/// Probes the local TaskGov admin Named Pipe (`{"cmd":"ping"}`) under a hard timeout,
/// rejecting `-fg` relay pipes and retrying transient `ERROR_PIPE_BUSY`.
pub(crate) fn probe_service_pipe_ping(pipe_name: &str, timeout_ms: u32) -> bool {
    let Some(body) = pipe_exchange_bounded(pipe_name, br#"{"cmd":"ping"}"#, timeout_ms) else {
        return false;
    };
    body.contains("\"ok\":true")
        && body.contains("\"service\":\"taskgov-rs\"")
        && !body.contains("\"pipe_role\":\"foreground_relay\"")
}

/// Requests graceful shutdown (`{"cmd":"stop"}`) so `ServiceRestoreGuard::drop` restores OS state.
pub(crate) fn send_pipe_stop(pipe_name: &str, timeout_ms: u32) -> bool {
    pipe_exchange_bounded(pipe_name, br#"{"cmd":"stop"}"#, timeout_ms)
        .is_some_and(|b| b.contains("\"ok\":true"))
}

/// Runs `wtm.exe` inside a Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) with stderr
/// captured to `stderr_log` so terminating the supervisor never leaves an orphaned `wtm.exe`.
pub(crate) fn run_supervised_child(
    wtm_exe: &Path,
    args: &[String],
    stderr_log: &Path,
) -> Result<i32, String> {
    let raw_job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    let job = if !raw_job.is_null() {
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            let _ = SetInformationJobObject(
                raw_job,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
        }
        Some(OwnedHandle(raw_job))
    } else {
        None
    };

    let stderr_stdio = OpenOptions::new()
        .create(true)
        .append(true)
        .open(stderr_log)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());

    let mut child = Command::new(wtm_exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr_stdio)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", wtm_exe.display()))?;

    if let Some(ref job_handle) = job {
        unsafe {
            let _ = AssignProcessToJobObject(job_handle.0, child.as_raw_handle() as HANDLE);
        }
    }

    let status = child
        .wait()
        .map_err(|e| format!("failed waiting on child: {e}"))?;
    Ok(status.code().unwrap_or(1))
}

const COMPRESSION_FORMAT_XPRESS_HUFF: u16 = 0x0004;
#[cfg(test)]
const COMPRESSION_ENGINE_MAXIMUM: u16 = 0x0100;

#[link(name = "ntdll")]
extern "system" {
    fn RtlGetCompressionWorkSpaceSize(
        compression_format_and_engine: u16,
        compress_buffer_work_space_size: *mut u32,
        compress_fragment_work_space_size: *mut u32,
    ) -> i32;

    #[cfg(test)]
    fn RtlCompressBuffer(
        compression_format_and_engine: u16,
        uncompressed_buffer: *const u8,
        uncompressed_buffer_size: u32,
        compressed_buffer: *mut u8,
        compressed_buffer_size: u32,
        uncompressed_chunk_size: u32,
        final_compressed_size: *mut u32,
        work_space: *mut core::ffi::c_void,
    ) -> i32;

    fn RtlDecompressBufferEx(
        compression_format: u16,
        uncompressed_buffer: *mut u8,
        uncompressed_buffer_size: u32,
        compressed_buffer: *const u8,
        compressed_buffer_size: u32,
        final_uncompressed_size: *mut u32,
        work_space: *mut core::ffi::c_void,
    ) -> i32;
}

/// Decompresses an `XPRESS_HUFF` buffer produced at build time using Windows native
/// `ntdll!RtlDecompressBufferEx` (zero external crates; supported on Windows 8/10/11).
pub(crate) fn decompress_xpress_huff(
    compressed: &[u8],
    expected_len: usize,
) -> Result<Vec<u8>, String> {
    if compressed.is_empty() || expected_len == 0 {
        return Err("Embedded offline payload is empty.".to_string());
    }
    let comp_len = u32::try_from(compressed.len())
        .map_err(|_| "Compressed payload exceeds 4 GiB limit.".to_string())?;
    let out_len = u32::try_from(expected_len)
        .map_err(|_| "Expected payload length exceeds 4 GiB limit.".to_string())?;

    let mut comp_ws_size = 0u32;
    let mut frag_ws_size = 0u32;
    let st = unsafe {
        RtlGetCompressionWorkSpaceSize(
            COMPRESSION_FORMAT_XPRESS_HUFF,
            &mut comp_ws_size,
            &mut frag_ws_size,
        )
    };
    if st < 0 {
        return Err(format!(
            "Windows XPRESS_HUFF workspace query failed (NTSTATUS 0x{:08x}).",
            st as u32
        ));
    }

    let ws_bytes = comp_ws_size.max(frag_ws_size) as usize;
    let mut workspace = vec![0u8; ws_bytes];
    let mut out = vec![0u8; expected_len];
    let mut final_size = 0u32;
    let st_dec = unsafe {
        RtlDecompressBufferEx(
            COMPRESSION_FORMAT_XPRESS_HUFF,
            out.as_mut_ptr(),
            out_len,
            compressed.as_ptr(),
            comp_len,
            &mut final_size,
            workspace.as_mut_ptr().cast(),
        )
    };
    if st_dec < 0 {
        return Err(format!(
            "Failed to decompress offline payload (NTSTATUS 0x{:08x}).",
            st_dec as u32
        ));
    }
    if final_size as usize != expected_len {
        return Err(format!(
            "Decompressed payload length mismatch (expected {expected_len}, got {final_size})."
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compress_xpress_huff_test(raw: &[u8]) -> Vec<u8> {
        let fmt = COMPRESSION_FORMAT_XPRESS_HUFF | COMPRESSION_ENGINE_MAXIMUM;
        let mut comp_ws_size = 0u32;
        let mut frag_ws_size = 0u32;
        let st =
            unsafe { RtlGetCompressionWorkSpaceSize(fmt, &mut comp_ws_size, &mut frag_ws_size) };
        assert!(st >= 0, "workspace query failed: 0x{:08x}", st as u32);
        let mut ws = vec![0u8; comp_ws_size as usize];
        let mut out = vec![0u8; raw.len() + raw.len() / 8 + 4096];
        let mut final_len = 0u32;
        let st = unsafe {
            RtlCompressBuffer(
                fmt,
                raw.as_ptr(),
                raw.len() as u32,
                out.as_mut_ptr(),
                out.len() as u32,
                4096,
                &mut final_len,
                ws.as_mut_ptr().cast(),
            )
        };
        assert!(st >= 0, "compress failed: 0x{:08x}", st as u32);
        out.truncate(final_len as usize);
        out
    }

    #[test]
    fn xpress_huff_round_trips_and_rejects_corrupt_buffers() {
        let mut sample = Vec::with_capacity(64 * 1024);
        for i in 0..8192u32 {
            sample.extend_from_slice(b"TaskGov-");
            sample.extend_from_slice(&i.to_le_bytes());
        }
        let compressed = compress_xpress_huff_test(&sample);
        assert!(
            compressed.len() < sample.len() / 2,
            "expected >2x compression on structured sample, got {}/{}",
            compressed.len(),
            sample.len()
        );
        let decoded = decompress_xpress_huff(&compressed, sample.len()).expect("round-trip");
        assert_eq!(decoded, sample);

        assert!(decompress_xpress_huff(&[], 128).is_err());
        assert!(decompress_xpress_huff(&compressed, sample.len() - 7).is_err());
        let mut corrupt = compressed.clone();
        for b in corrupt.iter_mut().take(32) {
            *b ^= 0xA5;
        }
        assert!(decompress_xpress_huff(&corrupt, sample.len()).is_err());
    }
}
