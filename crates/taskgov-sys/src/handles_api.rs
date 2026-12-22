//! Kernel handle table enumeration via `NtQueryInformationProcess(ProcessHandleInformation)`
//! (fast, per-PID, works under standard user tokens) with fallback to
//! `NtQuerySystemInformation(SystemExtendedHandleInformation)` for system-wide queries.
//!
//! Deliberately avoids querying blocking named-pipe object names synchronously on the
//! main thread so handle inspection can never hang or deadlock the collector.

use core::ffi::c_void;
use core::mem::{align_of, size_of};
use core::ptr;
use core::slice;
use std::collections::HashMap;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, PROCESS_QUERY_INFORMATION};

use crate::handle::OwnedHandle;
use crate::nt_types::{
    NtQueryInformationProcess, NtQueryObject, NtQuerySystemInformation, ObjectTypeInformation,
    ObjectTypesInformationHeader, ProcessHandleSnapshotHeader, ProcessHandleTableEntryInfo,
    SystemHandleInformationExHeader, SystemHandleTableEntryInfoEx, OBJECT_TYPES_INFORMATION_CLASS,
    PROCESS_HANDLE_INFORMATION_CLASS, STATUS_INFO_LENGTH_MISMATCH, STATUS_SUCCESS,
    SYSTEM_EXTENDED_HANDLE_INFORMATION_CLASS,
};
use crate::{SysError, SysResult};

const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005u32 as i32;
const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023u32 as i32;

#[inline]
fn align_up(value: usize, align: usize) -> usize {
    (value + align - 1) & !(align - 1)
}

/// Queries the Windows kernel object type table via `NtQueryObject(ObjectTypesInformation)`
/// and returns a map of `object_type_index -> type_name` (e.g., `File`, `Event`, `Mutant`, `Key`).
///
/// Intended to be called once and cached for the lifetime of the collector.
pub fn query_object_type_names() -> SysResult<HashMap<u16, String>> {
    const MAX_RETRIES: usize = 8;
    const MAX_BUF_BYTES: usize = 16 * 1024 * 1024;
    let mut buf: Vec<u8> = vec![0u8; 32 * 1024];

    let mut ok = false;
    for _ in 0..MAX_RETRIES {
        let mut return_len: u32 = 0;
        let status = unsafe {
            NtQueryObject(
                ptr::null_mut(),
                OBJECT_TYPES_INFORMATION_CLASS,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut return_len,
            )
        };

        if status == STATUS_INFO_LENGTH_MISMATCH
            || status == STATUS_BUFFER_OVERFLOW
            || status == STATUS_BUFFER_TOO_SMALL
        {
            let next_size = (return_len as usize)
                .saturating_add(8 * 1024)
                .max(buf.len().saturating_mul(2));
            if next_size > MAX_BUF_BYTES {
                return Err(SysError::BufferLimitExceeded {
                    api: "NtQueryObject(ObjectTypesInformation)",
                    requested: next_size,
                    max: MAX_BUF_BYTES,
                });
            }
            buf.resize(next_size, 0);
            continue;
        }

        if status != STATUS_SUCCESS {
            return Err(SysError::NtStatus {
                api: "NtQueryObject(ObjectTypesInformation)",
                status,
            });
        }

        ok = true;
        break;
    }
    if !ok {
        return Err(SysError::BufferLimitExceeded {
            api: "NtQueryObject(ObjectTypesInformation:retries)",
            requested: buf.len(),
            max: MAX_BUF_BYTES,
        });
    }

    let header_size = size_of::<ObjectTypesInformationHeader>();
    let entry_size = size_of::<ObjectTypeInformation>();
    let ptr_align = align_of::<usize>();
    if buf.len() < header_size {
        return Ok(HashMap::new());
    }

    let header = unsafe { &*(buf.as_ptr() as *const ObjectTypesInformationHeader) };
    let type_count = header.number_of_types as usize;
    let mut map = HashMap::with_capacity(type_count);

    let buf_start = buf.as_ptr() as usize;
    let buf_end = buf_start + buf.len();
    let mut offset = align_up(header_size, ptr_align);

    for idx in 0..type_count {
        if offset + entry_size > buf.len() {
            break;
        }
        let info = unsafe { &*(buf.as_ptr().add(offset) as *const ObjectTypeInformation) };

        let name = if !info.type_name.buffer.is_null() && info.type_name.length > 0 {
            let str_start = info.type_name.buffer as usize;
            let byte_len = info.type_name.length as usize;
            if str_start >= buf_start && str_start.saturating_add(byte_len) <= buf_end {
                let wide = unsafe { slice::from_raw_parts(info.type_name.buffer, byte_len / 2) };
                String::from_utf16_lossy(wide)
            } else {
                format!("Type#{}", info.type_index)
            }
        } else {
            format!("Type#{}", info.type_index)
        };

        let type_index = if info.type_index != 0 {
            info.type_index as u16
        } else {
            (idx + 2) as u16
        };
        map.insert(type_index, name);

        offset = offset
            .saturating_add(entry_size)
            .saturating_add(align_up(info.type_name.maximum_length as usize, ptr_align));
    }

    Ok(map)
}

/// Raw handle table entry owned by a Windows process.
#[derive(Debug, Clone, Copy)]
pub struct RawHandleEntry {
    pub pid: u32,
    pub handle_value: usize,
    pub object_type_index: u16,
    pub granted_access: u32,
    pub handle_attributes: u32,
}

/// Fast per-process handle enumeration via `NtQueryInformationProcess(ProcessHandleInformation)`.
fn enumerate_process_handles_fast(pid: u32) -> SysResult<Vec<RawHandleEntry>> {
    let owned_handle: Option<OwnedHandle>;
    let raw_handle: *mut c_void = if pid == std::process::id() {
        owned_handle = None;
        unsafe { GetCurrentProcess() }
    } else {
        let h = OwnedHandle::open_process(pid, PROCESS_QUERY_INFORMATION)?;
        let ptr = h.as_raw();
        owned_handle = Some(h);
        ptr
    };

    const MAX_RETRIES: usize = 8;
    const MAX_PROC_HANDLES_BUF: usize = 32 * 1024 * 1024;
    let mut buf: Vec<u8> = vec![0u8; 64 * 1024];
    let mut ok = false;
    for _ in 0..MAX_RETRIES {
        let mut return_len: u32 = 0;
        let status = unsafe {
            NtQueryInformationProcess(
                raw_handle,
                PROCESS_HANDLE_INFORMATION_CLASS,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut return_len,
            )
        };

        if status == STATUS_INFO_LENGTH_MISMATCH {
            let next_size = (return_len as usize)
                .saturating_add(32 * 1024)
                .max(buf.len().saturating_mul(2));
            if next_size > MAX_PROC_HANDLES_BUF {
                drop(owned_handle);
                return Err(SysError::BufferLimitExceeded {
                    api: "NtQueryInformationProcess(ProcessHandleInformation)",
                    requested: next_size,
                    max: MAX_PROC_HANDLES_BUF,
                });
            }
            buf.resize(next_size, 0);
            continue;
        }

        if status != STATUS_SUCCESS {
            drop(owned_handle);
            return Err(SysError::NtStatus {
                api: "NtQueryInformationProcess(ProcessHandleInformation)",
                status,
            });
        }
        ok = true;
        break;
    }
    drop(owned_handle);
    if !ok {
        return Err(SysError::BufferLimitExceeded {
            api: "NtQueryInformationProcess(ProcessHandleInformation:retries)",
            requested: buf.len(),
            max: MAX_PROC_HANDLES_BUF,
        });
    }

    let header_size = core::mem::size_of::<ProcessHandleSnapshotHeader>();
    let entry_size = core::mem::size_of::<ProcessHandleTableEntryInfo>();
    if buf.len() < header_size {
        return Ok(Vec::new());
    }

    let header = unsafe { &*(buf.as_ptr() as *const ProcessHandleSnapshotHeader) };
    let max_possible = (buf.len() - header_size) / entry_size;
    let count = header.number_of_handles.min(max_possible);
    let mut result = Vec::with_capacity(count);

    for i in 0..count {
        let entry = unsafe {
            &*(buf.as_ptr().add(header_size + i * entry_size)
                as *const ProcessHandleTableEntryInfo)
        };
        result.push(RawHandleEntry {
            pid,
            handle_value: entry.handle_value,
            object_type_index: entry.object_type_index as u16,
            granted_access: entry.granted_access,
            handle_attributes: entry.handle_attributes,
        });
    }

    Ok(result)
}

/// Enumerates open kernel handles across the system, optionally filtered to a single PID.
///
/// When `filter_pid` is `Some(pid)`, tries the lightweight per-PID
/// `NtQueryInformationProcess(ProcessHandleInformation)` first before falling back to
/// system-wide `SystemExtendedHandleInformation` (class 64).
pub fn enumerate_handles(filter_pid: Option<u32>) -> SysResult<Vec<RawHandleEntry>> {
    if let Some(pid) = filter_pid {
        if let Ok(entries) = enumerate_process_handles_fast(pid) {
            return Ok(entries);
        }
    }

    const MAX_RETRIES: usize = 8;
    const MAX_SYS_HANDLES_BUF: usize = 64 * 1024 * 1024;
    let mut buf: Vec<u8> = vec![0u8; 4 * 1024 * 1024];

    let mut ok = false;
    for _ in 0..MAX_RETRIES {
        let mut return_len: u32 = 0;
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_EXTENDED_HANDLE_INFORMATION_CLASS,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut return_len,
            )
        };

        if status == STATUS_INFO_LENGTH_MISMATCH {
            let next_size = (return_len as usize)
                .saturating_add(1024 * 1024)
                .max(buf.len().saturating_mul(2));
            if next_size > MAX_SYS_HANDLES_BUF {
                return Err(SysError::BufferLimitExceeded {
                    api: "NtQuerySystemInformation(SystemExtendedHandleInformation)",
                    requested: next_size,
                    max: MAX_SYS_HANDLES_BUF,
                });
            }
            buf.resize(next_size, 0);
            continue;
        }

        if status != STATUS_SUCCESS {
            return Err(SysError::NtStatus {
                api: "NtQuerySystemInformation(SystemExtendedHandleInformation)",
                status,
            });
        }

        ok = true;
        break;
    }
    if !ok {
        return Err(SysError::BufferLimitExceeded {
            api: "NtQuerySystemInformation(SystemExtendedHandleInformation:retries)",
            requested: buf.len(),
            max: MAX_SYS_HANDLES_BUF,
        });
    }

    let header_size = core::mem::size_of::<SystemHandleInformationExHeader>();
    let entry_size = core::mem::size_of::<SystemHandleTableEntryInfoEx>();
    if buf.len() < header_size {
        return Ok(Vec::new());
    }

    let header = unsafe { &*(buf.as_ptr() as *const SystemHandleInformationExHeader) };
    let max_possible = (buf.len() - header_size) / entry_size;
    let count = header.number_of_handles.min(max_possible);

    let mut result = Vec::with_capacity(if filter_pid.is_some() { 256 } else { count });

    for i in 0..count {
        let entry = unsafe {
            &*(buf.as_ptr().add(header_size + i * entry_size)
                as *const SystemHandleTableEntryInfoEx)
        };
        let pid = entry.unique_process_id as u32;
        if let Some(target) = filter_pid {
            if pid != target {
                continue;
            }
        }
        result.push(RawHandleEntry {
            pid,
            handle_value: entry.handle_value,
            object_type_index: entry.object_type_index,
            granted_access: entry.granted_access,
            handle_attributes: entry.handle_attributes,
        });
    }

    Ok(result)
}
