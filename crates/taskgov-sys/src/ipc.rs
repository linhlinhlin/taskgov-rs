//! Bounded Windows Local Named Pipe IPC (`\\.\pipe\taskgov-rs-v1`) with RAII handles.
//!
//! Enforces `PIPE_REJECT_REMOTE_CLIENTS` (local machine only) and TigerStyle hard upper
//! bounds (`MAX_IPC_FRAME_BYTES = 1 MiB`) on every length-prefixed frame so malformed or
//! hostile peers can never trigger unbounded allocations.

use core::mem::size_of;
use core::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL,
    FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_WAIT,
};

use crate::handle::OwnedHandle;
use crate::{SysError, SysResult};

/// Default local Named Pipe endpoint for administrative control of the 24/7 Service.
pub const DEFAULT_PIPE_NAME: &str = r"\\.\pipe\taskgov-rs-v1";

/// Default least-privilege local Named Pipe endpoint accepting ONLY Session-1 foreground reports.
pub const DEFAULT_FG_RELAY_PIPE_NAME: &str = r"\\.\pipe\taskgov-rs-v1-fg";

/// Explicit least-privilege SDDL for the dedicated foreground-report pipe (`B05`):
/// - LocalSystem (`SY`) and Builtin Administrators (`BA`): Generic All (`GA`)
/// - Local Authenticated Users (`AU`): Generic Read + Generic Write (`GRGW`) strictly on the
///   foreground-report endpoint (NEVER exposing `set_dry_run` or `stop`!).
pub const SDDL_FG_RELAY_PIPE: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)";

/// Derives the dedicated foreground-report pipe path paired with an admin control pipe.
pub fn foreground_relay_pipe_for(control_pipe: &str) -> String {
    format!("{control_pipe}-fg")
}

/// TigerStyle hard upper bound on any single IPC request or response frame (1 MiB).
pub const MAX_IPC_FRAME_BYTES: usize = 1024 * 1024;

const PIPE_BUFFER_BYTES: u32 = 64 * 1024;

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

fn write_all_raw(handle: &OwnedHandle, mut data: &[u8]) -> SysResult<()> {
    while !data.is_empty() {
        let chunk_len = data.len().min(u32::MAX as usize) as u32;
        let mut written: u32 = 0;
        let ok = unsafe {
            WriteFile(
                handle.as_raw(),
                data.as_ptr(),
                chunk_len,
                &mut written,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "WriteFile(NamedPipe)",
                code: unsafe { GetLastError() },
            });
        }
        if written == 0 {
            return Err(SysError::Win32 {
                api: "WriteFile(NamedPipe:zero_progress)",
                code: ERROR_BROKEN_PIPE,
            });
        }
        data = &data[written as usize..];
    }
    Ok(())
}

fn read_exact_raw(handle: &OwnedHandle, buf: &mut [u8]) -> SysResult<()> {
    let mut offset = 0usize;
    while offset < buf.len() {
        let remain = (buf.len() - offset).min(u32::MAX as usize) as u32;
        let mut read_now: u32 = 0;
        let ok = unsafe {
            ReadFile(
                handle.as_raw(),
                buf[offset..].as_mut_ptr(),
                remain,
                &mut read_now,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(SysError::Win32 {
                api: "ReadFile(NamedPipe)",
                code: unsafe { GetLastError() },
            });
        }
        if read_now == 0 {
            return Err(SysError::Win32 {
                api: "ReadFile(NamedPipe:eof)",
                code: ERROR_BROKEN_PIPE,
            });
        }
        offset += read_now as usize;
    }
    Ok(())
}

/// Writes a length-prefixed (`u32 LE`) frame up to [`MAX_IPC_FRAME_BYTES`] and flushes.
pub fn write_frame(handle: &OwnedHandle, payload: &[u8]) -> SysResult<()> {
    if payload.len() > MAX_IPC_FRAME_BYTES {
        return Err(SysError::IpcFrameTooLarge {
            len: payload.len(),
            max: MAX_IPC_FRAME_BYTES,
        });
    }
    let header = (payload.len() as u32).to_le_bytes();
    write_all_raw(handle, &header)?;
    write_all_raw(handle, payload)?;
    let _ = unsafe { FlushFileBuffers(handle.as_raw()) };
    Ok(())
}

/// Reads a bounded length-prefixed (`u32 LE`) frame up to [`MAX_IPC_FRAME_BYTES`].
pub fn read_frame(handle: &OwnedHandle) -> SysResult<Vec<u8>> {
    let mut header = [0u8; 4];
    read_exact_raw(handle, &mut header)?;
    let len = u32::from_le_bytes(header) as usize;
    if len > MAX_IPC_FRAME_BYTES {
        return Err(SysError::IpcFrameTooLarge {
            len,
            max: MAX_IPC_FRAME_BYTES,
        });
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        read_exact_raw(handle, &mut payload)?;
    }
    Ok(payload)
}

/// Local Windows Named Pipe server instance (single request/response cycle per accept).
#[must_use = "NamedPipeServer closes its pipe handle on Drop"]
pub struct NamedPipeServer {
    handle: OwnedHandle,
}

impl NamedPipeServer {
    /// Creates a local-only (`PIPE_REJECT_REMOTE_CLIENTS`) duplex byte-mode named pipe
    /// with Windows' restrictive default ACL (SYSTEM/Admins/CreatorOwner).
    pub fn create(pipe_name: &str) -> SysResult<Self> {
        Self::create_with_sddl(pipe_name, None)
    }

    /// Creates a local-only (`PIPE_REJECT_REMOTE_CLIENTS`) duplex named pipe applying an
    /// optional explicit SDDL security descriptor (`B05`) with RAII `LocalFree` cleanup.
    pub fn create_with_sddl(pipe_name: &str, sddl: Option<&str>) -> SysResult<Self> {
        struct OwnedSd(PSECURITY_DESCRIPTOR);
        impl Drop for OwnedSd {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        let _ = LocalFree(self.0);
                    }
                }
            }
        }

        let wide = to_wide_nul(pipe_name);
        let mut _owned_sd: Option<OwnedSd> = None;
        let mut sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: ptr::null_mut(),
            bInheritHandle: 0,
        };
        let sa_ptr = if let Some(sddl_str) = sddl {
            let wide_sddl = to_wide_nul(sddl_str);
            let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide_sddl.as_ptr(),
                    1, // SDDL_REVISION_1
                    &mut sd,
                    ptr::null_mut(),
                )
            };
            if ok == 0 || sd.is_null() {
                return Err(SysError::Win32 {
                    api: "ConvertStringSecurityDescriptorToSecurityDescriptorW",
                    code: unsafe { GetLastError() },
                });
            }
            sa.lpSecurityDescriptor = sd;
            _owned_sd = Some(OwnedSd(sd));
            &sa as *const SECURITY_ATTRIBUTES
        } else {
            ptr::null()
        };

        let raw = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                PIPE_BUFFER_BYTES,
                PIPE_BUFFER_BYTES,
                1_000,
                sa_ptr,
            )
        };
        let handle = OwnedHandle::new(raw, "CreateNamedPipeW")?;
        Ok(Self { handle })
    }

    /// Blocks until a local client connects, handles a single bounded request/response
    /// exchange via `handler`, flushes, and disconnects cleanly.
    pub fn accept_one(&self, handler: impl FnOnce(&[u8]) -> Vec<u8>) -> SysResult<()> {
        let connected = unsafe { ConnectNamedPipe(self.handle.as_raw(), ptr::null_mut()) };
        if connected == 0 {
            let err = unsafe { GetLastError() };
            if err != ERROR_PIPE_CONNECTED {
                return Err(SysError::Win32 {
                    api: "ConnectNamedPipe",
                    code: err,
                });
            }
        }

        let exchange = (|| -> SysResult<()> {
            let req = read_frame(&self.handle)?;
            let resp = handler(&req);
            write_frame(&self.handle, &resp)?;
            Ok(())
        })();

        unsafe {
            let _ = DisconnectNamedPipe(self.handle.as_raw());
        }

        match exchange {
            Ok(()) => Ok(()),
            Err(SysError::Win32 { code, .. })
                if code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA =>
            {
                Ok(())
            }
            Err(e) => Err(e),
        }
    }
}

/// Sends a single bounded request frame to a local Named Pipe server and returns its response.
///
/// Retries transient `ERROR_PIPE_BUSY` (`231`) against a single-instance anti-squatting server
/// using `WaitNamedPipeW` until `timeout_ms` elapses so overlapping thin-client UI and CLI
/// queries never spuriously fail or fall back to standalone mode (`B2`).
pub fn pipe_request(pipe_name: &str, payload: &[u8], timeout_ms: u32) -> SysResult<Vec<u8>> {
    if payload.len() > MAX_IPC_FRAME_BYTES {
        return Err(SysError::IpcFrameTooLarge {
            len: payload.len(),
            max: MAX_IPC_FRAME_BYTES,
        });
    }
    let wide = to_wide_nul(pipe_name);
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(1) as u64);

    let handle = loop {
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if !raw.is_null() && raw != INVALID_HANDLE_VALUE {
            break OwnedHandle::new(raw, "CreateFileW(NamedPipe)")?;
        }
        let err = unsafe { GetLastError() };
        if err != ERROR_PIPE_BUSY {
            return Err(SysError::Win32 {
                api: "CreateFileW(NamedPipe)",
                code: err,
            });
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(SysError::Win32 {
                api: "CreateFileW(NamedPipe:busy_timeout)",
                code: ERROR_PIPE_BUSY,
            });
        }
        let remain_ms = deadline
            .duration_since(now)
            .as_millis()
            .clamp(1, u32::MAX as u128) as u32;
        let _ = unsafe { WaitNamedPipeW(wide.as_ptr(), remain_ms) };
    };

    write_frame(&handle, payload)?;
    read_frame(&handle)
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::{pipe_request, NamedPipeServer, MAX_IPC_FRAME_BYTES};
    use crate::SysError;

    #[test]
    fn local_named_pipe_round_trip_and_oversized_rejection() {
        let pipe = format!(r"\\.\pipe\taskgov-rs-unit-{}", std::process::id());
        let server = NamedPipeServer::create(&pipe).expect("create named pipe");

        let srv_handle = thread::spawn(move || {
            server
                .accept_one(|req| {
                    let mut out = b"echo:".to_vec();
                    out.extend_from_slice(req);
                    out
                })
                .expect("accept one");
        });

        let resp = pipe_request(&pipe, b"ping-taskgov", 2_000).expect("pipe request");
        assert_eq!(resp, b"echo:ping-taskgov");
        srv_handle.join().expect("server thread");

        let huge = vec![0u8; MAX_IPC_FRAME_BYTES + 1];
        let err = pipe_request(&pipe, &huge, 100).expect_err("oversized must fail");
        assert!(matches!(err, SysError::IpcFrameTooLarge { .. }));
    }

    #[test]
    fn first_pipe_instance_rejects_duplicate_pipe_squatter() {
        let pipe = format!(r"\\.\pipe\taskgov-rs-squat-{}", std::process::id());
        let _owner = NamedPipeServer::create(&pipe).expect("primary pipe server");
        let dup = NamedPipeServer::create(&pipe);
        assert!(
            dup.is_err(),
            "FILE_FLAG_FIRST_PIPE_INSTANCE must prevent a second process from squatting the pipe"
        );
    }

    #[test]
    fn concurrent_clients_succeed_without_pipe_busy_failures() {
        let pipe = format!(r"\\.\pipe\taskgov-rs-busy-{}", std::process::id());
        let server = NamedPipeServer::create(&pipe).expect("create single-instance pipe");
        const CLIENT_THREADS: usize = 4;
        const REQS_PER_THREAD: usize = 4;
        const TOTAL_REQS: usize = CLIENT_THREADS * REQS_PER_THREAD;

        let srv = thread::spawn(move || {
            for _ in 0..TOTAL_REQS {
                server
                    .accept_one(|req| {
                        let mut out = b"ok:".to_vec();
                        out.extend_from_slice(req);
                        out
                    })
                    .expect("accept concurrent client");
            }
        });

        let clients: Vec<_> = (0..CLIENT_THREADS)
            .map(|tid| {
                let p = pipe.clone();
                thread::spawn(move || {
                    for seq in 0..REQS_PER_THREAD {
                        let msg = format!("t{tid}-r{seq}");
                        let resp = pipe_request(&p, msg.as_bytes(), 3_000)
                            .expect("concurrent pipe_request must retry ERROR_PIPE_BUSY cleanly");
                        assert_eq!(resp, format!("ok:{msg}").as_bytes());
                    }
                })
            })
            .collect();

        for c in clients {
            c.join().expect("client thread");
        }
        srv.join().expect("server thread");
    }
}
