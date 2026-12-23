//! Process, thread, image path, and foreground window inspection via NT & Win32 APIs.

use core::ffi::c_void;
use core::slice;
use windows_sys::Win32::System::Threading::{
    QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::handle::OwnedHandle;
use crate::nt_types::{
    NtQuerySystemInformation, SystemProcessInformation, SystemThreadInformation,
    STATUS_INFO_LENGTH_MISMATCH, STATUS_SUCCESS, SYSTEM_PROCESS_INFORMATION_CLASS,
};
use crate::{SysError, SysResult};

/// Raw per-thread telemetry decoded from `SYSTEM_THREAD_INFORMATION`.
#[derive(Debug, Clone)]
pub struct RawThreadEntry {
    pub tid: u32,
    pub pid: u32,
    pub kernel_time_100ns: u64,
    pub user_time_100ns: u64,
    pub create_time_100ns: i64,
    pub priority: i32,
    pub base_priority: i32,
    pub context_switches: u32,
    pub thread_state: u32,
    pub wait_reason: u32,
}

/// Raw per-process telemetry decoded from `SYSTEM_PROCESS_INFORMATION`.
#[derive(Debug, Clone)]
pub struct RawProcessEntry {
    pub pid: u32,
    pub parent_pid: u32,
    pub name: String,
    pub create_time_100ns: i64,
    pub kernel_time_100ns: u64,
    pub user_time_100ns: u64,
    pub cycle_time: u64,
    pub base_priority: i32,
    pub session_id: u32,
    pub handle_count: u32,
    pub thread_count: u32,
    pub working_set_bytes: u64,
    pub peak_working_set_bytes: u64,
    pub private_bytes: u64,
    pub page_fault_count: u32,
    pub read_ops: u64,
    pub write_ops: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    /// Zero-allocation sum of `SYSTEM_THREAD_INFORMATION.ContextSwitches` across all threads.
    pub total_context_switches: u64,
    /// Count of threads currently in NT `Running` state (`ThreadState == 2`).
    pub running_threads: u32,
    /// Count of threads currently in NT `Ready` / `Standby` / `DeferredReady` state (`1 | 3 | 7`).
    pub ready_threads: u32,
    /// Count of threads currently in NT `Waiting` state (`ThreadState == 5`).
    pub waiting_threads: u32,
    /// Count of threads waiting on synchronization/IPC primitives (for zero-syscall `WinLAVD`).
    pub sync_wait_threads: u32,
    /// Count of threads sleeping on timer/delay (`DelayExecution` / `WrDelayExecution`).
    pub waiting_delay_threads: u32,
    /// Count of threads waiting on page/memory/I/O queues (`FreePage/PageIn/WrQueue/VirtualMemory/PageOut`).
    pub waiting_io_threads: u32,
    /// Count of suspended threads (`Suspended` / `WrSuspended`).
    pub suspended_threads: u32,
    pub threads: Vec<RawThreadEntry>,
}

/// Queries all running processes and their threads in a single `NtQuerySystemInformation` call.
///
/// Reuses a caller-provided scratch buffer to avoid repeated heap allocations on every
/// 1-second sampling tick.
pub fn query_processes_and_threads(scratch: &mut Vec<u8>) -> SysResult<Vec<RawProcessEntry>> {
    query_processes_with_options(scratch, true)
}

/// Queries all running processes in a single `NtQuerySystemInformation` call, optionally
/// skipping per-thread decoding when only process-level telemetry is needed (`watch` / governor).
pub fn query_processes_with_options(
    scratch: &mut Vec<u8>,
    include_threads: bool,
) -> SysResult<Vec<RawProcessEntry>> {
    query_processes_filtered_threads(scratch, include_threads, None)
}

/// Queries all running processes in a single `NtQuerySystemInformation` call, decoding
/// `SYSTEM_THREAD_INFORMATION` entries only when `include_all_threads` is `true` OR
/// when `thread_pid_filter == Some(pid)` (avoids decoding ~4,000 non-foreground threads
/// on steady-state governor ticks).
pub fn query_processes_filtered_threads(
    scratch: &mut Vec<u8>,
    include_all_threads: bool,
    thread_pid_filter: Option<u32>,
) -> SysResult<Vec<RawProcessEntry>> {
    const MAX_NT_RETRIES: usize = 8;
    const MAX_NT_BUFFER_BYTES: usize = 64 * 1024 * 1024;

    if scratch.len() < 512 * 1024 {
        scratch.resize(512 * 1024, 0);
    }

    let mut valid_len: Option<usize> = None;
    for _ in 0..MAX_NT_RETRIES {
        let mut return_len: u32 = 0;
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_INFORMATION_CLASS,
                scratch.as_mut_ptr() as *mut c_void,
                scratch.len() as u32,
                &mut return_len,
            )
        };

        if status == STATUS_INFO_LENGTH_MISMATCH {
            // Size tightly to kernel-reported `return_len + 64 KiB` (avoiding 2× memory overshoot!).
            let next_size = if return_len as usize > scratch.len() {
                (return_len as usize).saturating_add(64 * 1024)
            } else {
                scratch.len().saturating_add(256 * 1024)
            };
            if next_size > MAX_NT_BUFFER_BYTES {
                return Err(SysError::BufferLimitExceeded {
                    api: "NtQuerySystemInformation(SystemProcessInformation)",
                    requested: next_size,
                    max: MAX_NT_BUFFER_BYTES,
                });
            }
            scratch.resize(next_size, 0);
            continue;
        }

        if status != STATUS_SUCCESS {
            return Err(SysError::NtStatus {
                api: "NtQuerySystemInformation(SystemProcessInformation)",
                status,
            });
        }

        let filled = if return_len > 0 {
            (return_len as usize).min(scratch.len())
        } else {
            scratch.len()
        };
        valid_len = Some(filled);
        break;
    }

    let Some(buf_len) = valid_len else {
        return Err(SysError::BufferLimitExceeded {
            api: "NtQuerySystemInformation(SystemProcessInformation:retries)",
            requested: scratch.len(),
            max: MAX_NT_BUFFER_BYTES,
        });
    };

    let mut processes = Vec::with_capacity(384);
    let mut offset: usize = 0;

    while offset + core::mem::size_of::<SystemProcessInformation>() <= buf_len {
        let info = unsafe {
            core::ptr::read_unaligned(
                scratch.as_ptr().add(offset) as *const SystemProcessInformation
            )
        };
        let entry_end = if info.next_entry_offset != 0 {
            offset
                .saturating_add(info.next_entry_offset as usize)
                .min(buf_len)
        } else {
            buf_len
        };

        let pid = info.unique_process_id as u32;
        let parent_pid = info.inherited_from_unique_process_id as u32;

        let name = if pid == 0 {
            "System Idle Process".to_string()
        } else if !info.image_name.buffer.is_null() && info.image_name.length > 0 {
            let wchar_len = (info.image_name.length / 2) as usize;
            let wide = unsafe { slice::from_raw_parts(info.image_name.buffer, wchar_len) };
            String::from_utf16_lossy(wide)
        } else {
            format!("PID {pid}")
        };

        let thread_count = info.number_of_threads;
        let decode_threads = include_all_threads || thread_pid_filter == Some(pid);
        let threads_offset = offset + core::mem::size_of::<SystemProcessInformation>();
        let thread_struct_size = core::mem::size_of::<SystemThreadInformation>();
        let mut total_context_switches: u64 = 0;
        let mut running_threads: u32 = 0;
        let mut ready_threads: u32 = 0;
        let mut waiting_threads: u32 = 0;
        let mut sync_wait_threads: u32 = 0;
        let mut waiting_delay_threads: u32 = 0;
        let mut waiting_io_threads: u32 = 0;
        let mut suspended_threads: u32 = 0;
        let mut threads = if decode_threads {
            Vec::with_capacity(thread_count as usize)
        } else {
            Vec::new()
        };

        // Zero-allocation aggregate scan over the already-fetched `SystemThreadInformation`
        // buffer: gives every process exact context-switch & all-state thread counts for `WinLAVD`
        // and the live All-Thread States / Wait Queue monitor with ZERO extra syscalls.
        for i in 0..(thread_count as usize) {
            let t_off = threads_offset + i * thread_struct_size;
            if t_off + thread_struct_size > entry_end {
                break;
            }
            let t = unsafe {
                core::ptr::read_unaligned(
                    scratch.as_ptr().add(t_off) as *const SystemThreadInformation
                )
            };
            total_context_switches =
                total_context_switches.saturating_add(t.context_switches as u64);
            match t.thread_state {
                2 => running_threads = running_threads.saturating_add(1),
                1 | 3 | 7 => ready_threads = ready_threads.saturating_add(1),
                5 => {
                    waiting_threads = waiting_threads.saturating_add(1);
                    // Executive(0), UserRequest(6), EventPair(14), LpcReceive/Reply(16,17),
                    // WrResource(27), WrPushLock(28), WrMutex(29): sync/IPC/event-driven waits.
                    if matches!(t.wait_reason, 0 | 6 | 14 | 16 | 17 | 27 | 28 | 29) {
                        sync_wait_threads = sync_wait_threads.saturating_add(1);
                    } else if matches!(t.wait_reason, 4 | 11) {
                        waiting_delay_threads = waiting_delay_threads.saturating_add(1);
                    } else if matches!(t.wait_reason, 5 | 12) {
                        suspended_threads = suspended_threads.saturating_add(1);
                    } else if matches!(t.wait_reason, 1 | 2 | 8 | 9 | 15 | 18 | 19) {
                        waiting_io_threads = waiting_io_threads.saturating_add(1);
                    }
                }
                _ => {}
            }
            if decode_threads {
                threads.push(RawThreadEntry {
                    tid: t.client_id.unique_thread as u32,
                    pid: t.client_id.unique_process as u32,
                    kernel_time_100ns: t.kernel_time.max(0) as u64,
                    user_time_100ns: t.user_time.max(0) as u64,
                    create_time_100ns: t.create_time,
                    priority: t.priority,
                    base_priority: t.base_priority,
                    context_switches: t.context_switches,
                    thread_state: t.thread_state,
                    wait_reason: t.wait_reason,
                });
            }
        }

        processes.push(RawProcessEntry {
            pid,
            parent_pid,
            name,
            create_time_100ns: info.create_time,
            kernel_time_100ns: info.kernel_time.max(0) as u64,
            user_time_100ns: info.user_time.max(0) as u64,
            cycle_time: info.cycle_time,
            base_priority: info.base_priority,
            session_id: info.session_id,
            handle_count: info.handle_count,
            thread_count,
            working_set_bytes: info.working_set_size as u64,
            peak_working_set_bytes: info.peak_working_set_size as u64,
            private_bytes: info.pagefile_usage as u64,
            page_fault_count: info.page_fault_count,
            read_ops: info.read_operation_count.max(0) as u64,
            write_ops: info.write_operation_count.max(0) as u64,
            read_bytes: info.read_transfer_count.max(0) as u64,
            write_bytes: info.write_transfer_count.max(0) as u64,
            total_context_switches,
            running_threads,
            ready_threads,
            waiting_threads,
            sync_wait_threads,
            waiting_delay_threads,
            waiting_io_threads,
            suspended_threads,
            threads,
        });

        if info.next_entry_offset == 0 {
            break;
        }
        offset = offset.saturating_add(info.next_entry_offset as usize);
    }

    Ok(processes)
}

/// On-demand single-process thread enumeration (avoids holding all ~4,000 threads on every tick).
pub fn query_process_threads_only(pid: u32) -> SysResult<Vec<RawThreadEntry>> {
    let mut scratch = Vec::with_capacity(512 * 1024);
    let procs = query_processes_filtered_threads(&mut scratch, false, Some(pid))?;
    Ok(procs
        .into_iter()
        .find(|p| p.pid == pid)
        .map(|p| p.threads)
        .unwrap_or_default())
}

/// Queries the full Win32 executable path for a PID using `PROCESS_QUERY_LIMITED_INFORMATION`.
///
/// Returns `None` for kernel/idle processes or protected processes where access is denied.
pub fn query_process_image_path(pid: u32) -> Option<String> {
    if pid == 0 || pid == 4 {
        return None;
    }

    let handle = OwnedHandle::open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;

    let ok = unsafe { QueryFullProcessImageNameW(handle.as_raw(), 0, buf.as_mut_ptr(), &mut len) };
    if ok == 0 || len == 0 {
        return None;
    }

    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// Returns the PID owning the currently active foreground window, if any.
pub fn get_foreground_pid() -> Option<u32> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 {
        None
    } else {
        Some(pid)
    }
}
