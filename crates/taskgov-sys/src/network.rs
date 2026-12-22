//! TCP and UDP network socket/port enumeration mapped to owning PIDs via `iphlpapi.dll`.

use core::ffi::c_void;
use core::ptr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetExtendedTcpTable, GetExtendedUdpTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK,
    IF_TYPE_TUNNEL, MIB_IF_TABLE2, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID,
    MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, MIB_UDP6ROW_OWNER_PID, MIB_UDP6TABLE_OWNER_PID,
    MIB_UDPROW_OWNER_PID, MIB_UDPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

use crate::{SysError, SysResult};

/// Aggregate network byte counters across active non-loopback network interfaces.
#[derive(Debug, Clone, Copy, Default)]
pub struct NetworkCountersRaw {
    pub in_octets: u64,
    pub out_octets: u64,
    pub active_interfaces: usize,
}

/// RAII guard for tables allocated by `iphlpapi.dll` (e.g. `GetIfTable2`),
/// deterministically calling `FreeMibTable` on `Drop`.
struct MibTableGuard<T> {
    ptr: *mut T,
}

impl<T> Drop for MibTableGuard<T> {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                FreeMibTable(self.ptr as *const c_void);
            }
            self.ptr = ptr::null_mut();
        }
    }
}

/// Queries cumulative RX/TX bytes across active non-filter, non-loopback interfaces via `GetIfTable2`.
///
/// Prefers physical/hardware NICs (`HardwareInterface` flag) to prevent double-counting
/// virtual bridge/WFP filter layers, falling back to non-filter virtual NICs if no hardware
/// interface is currently up (e.g., inside a VM or VPN-only environment).
pub fn query_network_counters() -> SysResult<NetworkCountersRaw> {
    let mut table_ptr: *mut MIB_IF_TABLE2 = ptr::null_mut();
    let status = unsafe { GetIfTable2(&mut table_ptr) };
    if status != NO_ERROR || table_ptr.is_null() {
        return Err(SysError::Win32 {
            api: "GetIfTable2",
            code: status,
        });
    }
    let _guard = MibTableGuard { ptr: table_ptr };

    let table = unsafe { &*table_ptr };
    let count = table.NumEntries as usize;
    let rows_ptr = table.Table.as_ptr();

    let mut hw = NetworkCountersRaw::default();
    let mut non_filter = NetworkCountersRaw::default();

    for i in 0..count {
        let row = unsafe { &*rows_ptr.add(i) };
        if row.OperStatus != IfOperStatusUp {
            continue;
        }
        if row.Type == IF_TYPE_SOFTWARE_LOOPBACK || row.Type == IF_TYPE_TUNNEL {
            continue;
        }
        let flags = row.InterfaceAndOperStatusFlags._bitfield;
        let is_hardware = (flags & 0x01) != 0;
        let is_filter = (flags & 0x02) != 0;
        if is_filter {
            continue;
        }

        non_filter.in_octets = non_filter.in_octets.saturating_add(row.InOctets);
        non_filter.out_octets = non_filter.out_octets.saturating_add(row.OutOctets);
        non_filter.active_interfaces += 1;

        if is_hardware {
            hw.in_octets = hw.in_octets.saturating_add(row.InOctets);
            hw.out_octets = hw.out_octets.saturating_add(row.OutOctets);
            hw.active_interfaces += 1;
        }
    }

    if hw.active_interfaces > 0 {
        Ok(hw)
    } else {
        Ok(non_filter)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortProtocol {
    Tcp4,
    Tcp6,
    Udp4,
    Udp6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcpState {
    Closed,
    Listen,
    SynSent,
    SynRcvd,
    Established,
    FinWait1,
    FinWait2,
    CloseWait,
    Closing,
    LastAck,
    TimeWait,
    DeleteTcb,
    Unknown(u32),
}

impl TcpState {
    fn from_mib(state: u32) -> Self {
        match state {
            1 => Self::Closed,
            2 => Self::Listen,
            3 => Self::SynSent,
            4 => Self::SynRcvd,
            5 => Self::Established,
            6 => Self::FinWait1,
            7 => Self::FinWait2,
            8 => Self::CloseWait,
            9 => Self::Closing,
            10 => Self::LastAck,
            11 => Self::TimeWait,
            12 => Self::DeleteTcb,
            other => Self::Unknown(other),
        }
    }
}

/// Raw TCP/UDP socket entry associated with a Windows PID.
#[derive(Debug, Clone)]
pub struct RawPortEntry {
    pub protocol: PortProtocol,
    pub local_addr: IpAddr,
    pub local_port: u16,
    pub remote_addr: Option<IpAddr>,
    pub remote_port: Option<u16>,
    pub tcp_state: Option<TcpState>,
    pub pid: u32,
}

#[inline]
fn decode_port(raw_dword: u32) -> u16 {
    u16::from_be((raw_dword & 0xFFFF) as u16)
}

#[inline]
fn decode_ipv4(raw_dword: u32) -> IpAddr {
    IpAddr::V4(Ipv4Addr::from(raw_dword.to_ne_bytes()))
}

fn query_tcp4(out: &mut Vec<RawPortEntry>) -> SysResult<()> {
    let mut size: u32 = 0;
    let first = unsafe {
        GetExtendedTcpTable(
            ptr::null_mut(),
            &mut size,
            0,
            AF_INET as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if first != ERROR_INSUFFICIENT_BUFFER && first != NO_ERROR {
        return Err(SysError::Win32 {
            api: "GetExtendedTcpTable(AF_INET)",
            code: first,
        });
    }
    if size == 0 {
        return Ok(());
    }

    let mut buf = vec![0u8; size as usize + 4096];
    let mut actual_size = buf.len() as u32;
    let code = unsafe {
        GetExtendedTcpTable(
            buf.as_mut_ptr() as *mut c_void,
            &mut actual_size,
            0,
            AF_INET as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if code != NO_ERROR {
        return Err(SysError::Win32 {
            api: "GetExtendedTcpTable(AF_INET)",
            code,
        });
    }

    let table = unsafe { &*(buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID) };
    let count = table.dwNumEntries as usize;
    let rows_ptr = table.table.as_ptr();

    for i in 0..count {
        let row: MIB_TCPROW_OWNER_PID = unsafe { *rows_ptr.add(i) };
        let state = TcpState::from_mib(row.dwState);
        let remote_port = if state == TcpState::Listen {
            0
        } else {
            decode_port(row.dwRemotePort)
        };
        out.push(RawPortEntry {
            protocol: PortProtocol::Tcp4,
            local_addr: decode_ipv4(row.dwLocalAddr),
            local_port: decode_port(row.dwLocalPort),
            remote_addr: Some(decode_ipv4(row.dwRemoteAddr)),
            remote_port: Some(remote_port),
            tcp_state: Some(state),
            pid: row.dwOwningPid,
        });
    }
    Ok(())
}

fn query_tcp6(out: &mut Vec<RawPortEntry>) -> SysResult<()> {
    let mut size: u32 = 0;
    let first = unsafe {
        GetExtendedTcpTable(
            ptr::null_mut(),
            &mut size,
            0,
            AF_INET6 as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if first != ERROR_INSUFFICIENT_BUFFER && first != NO_ERROR {
        // IPv6 stack might be disabled; degrade gracefully only if unsupported
        return Ok(());
    }
    if size == 0 {
        return Ok(());
    }

    let mut buf = vec![0u8; size as usize + 4096];
    let mut actual_size = buf.len() as u32;
    let code = unsafe {
        GetExtendedTcpTable(
            buf.as_mut_ptr() as *mut c_void,
            &mut actual_size,
            0,
            AF_INET6 as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if code != NO_ERROR {
        return Err(SysError::Win32 {
            api: "GetExtendedTcpTable(AF_INET6)",
            code,
        });
    }

    let table = unsafe { &*(buf.as_ptr() as *const MIB_TCP6TABLE_OWNER_PID) };
    let count = table.dwNumEntries as usize;
    let rows_ptr = table.table.as_ptr();

    for i in 0..count {
        let row: MIB_TCP6ROW_OWNER_PID = unsafe { *rows_ptr.add(i) };
        let state = TcpState::from_mib(row.dwState);
        let remote_port = if state == TcpState::Listen {
            0
        } else {
            decode_port(row.dwRemotePort)
        };
        out.push(RawPortEntry {
            protocol: PortProtocol::Tcp6,
            local_addr: IpAddr::V6(Ipv6Addr::from(row.ucLocalAddr)),
            local_port: decode_port(row.dwLocalPort),
            remote_addr: Some(IpAddr::V6(Ipv6Addr::from(row.ucRemoteAddr))),
            remote_port: Some(remote_port),
            tcp_state: Some(state),
            pid: row.dwOwningPid,
        });
    }
    Ok(())
}

fn query_udp4(out: &mut Vec<RawPortEntry>) -> SysResult<()> {
    let mut size: u32 = 0;
    let first = unsafe {
        GetExtendedUdpTable(
            ptr::null_mut(),
            &mut size,
            0,
            AF_INET as u32,
            UDP_TABLE_OWNER_PID,
            0,
        )
    };
    if first != ERROR_INSUFFICIENT_BUFFER && first != NO_ERROR {
        return Err(SysError::Win32 {
            api: "GetExtendedUdpTable(AF_INET)",
            code: first,
        });
    }
    if size == 0 {
        return Ok(());
    }

    let mut buf = vec![0u8; size as usize + 4096];
    let mut actual_size = buf.len() as u32;
    let code = unsafe {
        GetExtendedUdpTable(
            buf.as_mut_ptr() as *mut c_void,
            &mut actual_size,
            0,
            AF_INET as u32,
            UDP_TABLE_OWNER_PID,
            0,
        )
    };
    if code != NO_ERROR {
        return Err(SysError::Win32 {
            api: "GetExtendedUdpTable(AF_INET)",
            code,
        });
    }

    let table = unsafe { &*(buf.as_ptr() as *const MIB_UDPTABLE_OWNER_PID) };
    let count = table.dwNumEntries as usize;
    let rows_ptr = table.table.as_ptr();

    for i in 0..count {
        let row: MIB_UDPROW_OWNER_PID = unsafe { *rows_ptr.add(i) };
        out.push(RawPortEntry {
            protocol: PortProtocol::Udp4,
            local_addr: decode_ipv4(row.dwLocalAddr),
            local_port: decode_port(row.dwLocalPort),
            remote_addr: None,
            remote_port: None,
            tcp_state: None,
            pid: row.dwOwningPid,
        });
    }
    Ok(())
}

fn query_udp6(out: &mut Vec<RawPortEntry>) -> SysResult<()> {
    let mut size: u32 = 0;
    let first = unsafe {
        GetExtendedUdpTable(
            ptr::null_mut(),
            &mut size,
            0,
            AF_INET6 as u32,
            UDP_TABLE_OWNER_PID,
            0,
        )
    };
    if first != ERROR_INSUFFICIENT_BUFFER && first != NO_ERROR {
        return Ok(());
    }
    if size == 0 {
        return Ok(());
    }

    let mut buf = vec![0u8; size as usize + 4096];
    let mut actual_size = buf.len() as u32;
    let code = unsafe {
        GetExtendedUdpTable(
            buf.as_mut_ptr() as *mut c_void,
            &mut actual_size,
            0,
            AF_INET6 as u32,
            UDP_TABLE_OWNER_PID,
            0,
        )
    };
    if code != NO_ERROR {
        return Err(SysError::Win32 {
            api: "GetExtendedUdpTable(AF_INET6)",
            code,
        });
    }

    let table = unsafe { &*(buf.as_ptr() as *const MIB_UDP6TABLE_OWNER_PID) };
    let count = table.dwNumEntries as usize;
    let rows_ptr = table.table.as_ptr();

    for i in 0..count {
        let row: MIB_UDP6ROW_OWNER_PID = unsafe { *rows_ptr.add(i) };
        out.push(RawPortEntry {
            protocol: PortProtocol::Udp6,
            local_addr: IpAddr::V6(Ipv6Addr::from(row.ucLocalAddr)),
            local_port: decode_port(row.dwLocalPort),
            remote_addr: None,
            remote_port: None,
            tcp_state: None,
            pid: row.dwOwningPid,
        });
    }
    Ok(())
}

/// Enumerates all active TCP (IPv4/IPv6) and UDP (IPv4/IPv6) endpoints with owning PIDs.
pub fn enumerate_network_ports() -> SysResult<Vec<RawPortEntry>> {
    let mut entries = Vec::with_capacity(256);
    query_tcp4(&mut entries)?;
    query_tcp6(&mut entries)?;
    query_udp4(&mut entries)?;
    query_udp6(&mut entries)?;
    Ok(entries)
}
