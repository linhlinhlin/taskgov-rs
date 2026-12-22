//! Wait Chain Traversal (WCT) API wrapper for detecting blocked threads and deadlocks.

use core::ffi::c_void;
use core::mem::MaybeUninit;
use core::ptr;
use windows_sys::Win32::Foundation::{GetLastError, BOOL};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CloseThreadWaitChainSession, GetThreadWaitChain, OpenThreadWaitChainSession,
    WAITCHAIN_NODE_INFO, WCT_MAX_NODE_COUNT, WCT_OUT_OF_PROC_COM_FLAG, WCT_OUT_OF_PROC_CS_FLAG,
    WCT_OUT_OF_PROC_FLAG,
};

use crate::{SysError, SysResult};

/// Opaque Windows Wait Chain Traversal session handle (`HWCT`).
pub type Hwct = *mut c_void;

/// RAII wrapper around a synchronous Windows Wait Chain Traversal session (`HWCT`).
#[must_use = "OwnedWctSession closes the WCT session when dropped"]
pub struct OwnedWctSession {
    raw: Hwct,
}

impl OwnedWctSession {
    /// Opens a synchronous WCT session.
    pub fn open() -> SysResult<Self> {
        let raw = unsafe { OpenThreadWaitChainSession(0, None) };
        if raw.is_null() {
            return Err(SysError::Win32 {
                api: "OpenThreadWaitChainSession",
                code: unsafe { GetLastError() },
            });
        }
        Ok(Self { raw })
    }

    #[inline]
    pub fn as_raw(&self) -> Hwct {
        self.raw
    }
}

impl Drop for OwnedWctSession {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                CloseThreadWaitChainSession(self.raw);
            }
            self.raw = ptr::null_mut();
        }
    }
}

/// Decoded node in a Windows Wait Chain.
#[derive(Debug, Clone)]
pub struct RawWaitChainNode {
    pub object_type: &'static str,
    pub object_status: &'static str,
    pub process_id: Option<u32>,
    pub thread_id: Option<u32>,
    pub wait_time: Option<u32>,
    pub context_switches: Option<u32>,
    pub lock_name: Option<String>,
}

/// Result of querying a single thread's wait chain.
#[derive(Debug, Clone)]
pub struct RawWaitChainReport {
    pub thread_id: u32,
    pub is_deadlock_cycle: bool,
    pub nodes: Vec<RawWaitChainNode>,
}

fn wct_object_type_name(val: i32) -> &'static str {
    match val {
        1 => "CriticalSection",
        2 => "SendMessage",
        3 => "Mutex",
        4 => "Alpc",
        5 => "Com",
        6 => "ThreadWait",
        7 => "ProcessWait",
        8 => "Thread",
        9 => "ComActivation",
        10 => "Unknown",
        11 => "SocketIo",
        12 => "SmbIo",
        _ => "Other",
    }
}

fn wct_object_status_name(val: i32) -> &'static str {
    match val {
        1 => "NoAccess",
        2 => "Running",
        3 => "Blocked",
        4 => "PidOnly",
        5 => "PidOnlyRpcss",
        6 => "Owned",
        7 => "NotOwned",
        8 => "Abandoned",
        9 => "Unknown",
        10 => "Error",
        _ => "Other",
    }
}

/// Queries the full wait chain for `tid` (including out-of-proc COM & CS; for deep `wtm inspect`).
pub fn query_thread_wait_chain(
    session: &OwnedWctSession,
    tid: u32,
) -> SysResult<RawWaitChainReport> {
    query_thread_wait_chain_with_flags(
        session,
        tid,
        WCT_OUT_OF_PROC_FLAG | WCT_OUT_OF_PROC_COM_FLAG | WCT_OUT_OF_PROC_CS_FLAG,
    )
}

/// Fast, non-COM cross-process Wait Chain Traversal (`WCT_OUT_OF_PROC_FLAG` only).
///
/// Traces kernel Mutex, ALPC, SendMessage, ThreadWait, and ProcessWait chains across
/// processes without synchronous cross-process COM RPC calls that can stall under 100% CPU.
pub fn query_thread_wait_chain_fast(
    session: &OwnedWctSession,
    tid: u32,
) -> SysResult<RawWaitChainReport> {
    query_thread_wait_chain_with_flags(session, tid, WCT_OUT_OF_PROC_FLAG)
}

fn query_thread_wait_chain_with_flags(
    session: &OwnedWctSession,
    tid: u32,
    flags: u32,
) -> SysResult<RawWaitChainReport> {
    let mut node_count: u32 = WCT_MAX_NODE_COUNT;
    let mut nodes: [MaybeUninit<WAITCHAIN_NODE_INFO>; 16] =
        unsafe { MaybeUninit::uninit().assume_init() };
    let mut is_cycle: BOOL = 0;

    let ok = unsafe {
        GetThreadWaitChain(
            session.as_raw(),
            0,
            flags,
            tid,
            &mut node_count,
            nodes.as_mut_ptr() as *mut WAITCHAIN_NODE_INFO,
            &mut is_cycle,
        )
    };

    if ok == 0 {
        return Err(SysError::Win32 {
            api: "GetThreadWaitChain",
            code: unsafe { GetLastError() },
        });
    }

    let count = (node_count as usize).min(16);
    let mut parsed = Vec::with_capacity(count);

    for item in nodes.iter().take(count) {
        let node = unsafe { item.assume_init_read() };
        let obj_type = node.ObjectType;
        let obj_status = node.ObjectStatus;

        // WctThreadType == 8
        if obj_type == 8 {
            let t = unsafe { node.Anonymous.ThreadObject };
            parsed.push(RawWaitChainNode {
                object_type: wct_object_type_name(obj_type),
                object_status: wct_object_status_name(obj_status),
                process_id: Some(t.ProcessId),
                thread_id: Some(t.ThreadId),
                wait_time: Some(t.WaitTime),
                context_switches: Some(t.ContextSwitches),
                lock_name: None,
            });
        } else {
            let lock = unsafe { node.Anonymous.LockObject };
            let nul_pos = lock
                .ObjectName
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(lock.ObjectName.len());
            let lock_name = if nul_pos > 0 {
                Some(String::from_utf16_lossy(&lock.ObjectName[..nul_pos]))
            } else {
                None
            };
            parsed.push(RawWaitChainNode {
                object_type: wct_object_type_name(obj_type),
                object_status: wct_object_status_name(obj_status),
                process_id: None,
                thread_id: None,
                wait_time: None,
                context_switches: None,
                lock_name,
            });
        }
    }

    Ok(RawWaitChainReport {
        thread_id: tid,
        is_deadlock_cycle: is_cycle != 0,
        nodes: parsed,
    })
}
