//! Windows Power Plan GUID parsing, query, and switching (`PowerGetActiveScheme` / `PowerSetActiveScheme`).

use core::fmt;
use core::ptr;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL};
use windows_sys::Win32::System::Power::{PowerGetActiveScheme, PowerSetActiveScheme};

use crate::{SysError, SysResult};

/// Windows Power Plan scheme GUID with standard built-in plan constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PowerSchemeGuid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl PowerSchemeGuid {
    pub const BALANCED: Self = Self {
        data1: 0x381b_4222,
        data2: 0xf694,
        data3: 0x41f0,
        data4: [0x96, 0x85, 0xff, 0x5b, 0xb2, 0x60, 0xdf, 0x2e],
    };

    pub const HIGH_PERFORMANCE: Self = Self {
        data1: 0x8c5e_7fda,
        data2: 0xe8bf,
        data3: 0x4a96,
        data4: [0x9a, 0x85, 0xa6, 0xe2, 0x3a, 0x8c, 0x63, 0x5c],
    };

    pub const POWER_SAVER: Self = Self {
        data1: 0xa184_1308,
        data2: 0x3541,
        data3: 0x4fab,
        data4: [0xbc, 0x81, 0xf7, 0x15, 0x56, 0xf2, 0x0b, 0x4a],
    };

    pub const ULTIMATE_PERFORMANCE: Self = Self {
        data1: 0xe9a4_2b02,
        data2: 0xd5df,
        data3: 0x448d,
        data4: [0xaa, 0x00, 0x03, 0xf1, 0x47, 0x49, 0xeb, 0x61],
    };

    pub const fn from_win32(g: GUID) -> Self {
        Self {
            data1: g.data1,
            data2: g.data2,
            data3: g.data3,
            data4: g.data4,
        }
    }

    pub const fn to_win32(self) -> GUID {
        GUID {
            data1: self.data1,
            data2: self.data2,
            data3: self.data3,
            data4: self.data4,
        }
    }

    /// Parses a standard hyphenated GUID (`xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`).
    /// Validates ASCII and exact field widths before slicing so malformed UTF-8 cannot panic.
    pub fn parse(s: &str) -> Option<Self> {
        let trimmed = s.trim().trim_matches(|c| c == '{' || c == '}');
        if !trimmed.is_ascii() {
            return None;
        }
        let parts: Vec<&str> = trimmed.split('-').collect();
        if parts.len() != 5
            || parts[0].len() != 8
            || parts[1].len() != 4
            || parts[2].len() != 4
            || parts[3].len() != 4
            || parts[4].len() != 12
        {
            return None;
        }
        let data1 = u32::from_str_radix(parts[0], 16).ok()?;
        let data2 = u16::from_str_radix(parts[1], 16).ok()?;
        let data3 = u16::from_str_radix(parts[2], 16).ok()?;
        let mut data4 = [0u8; 8];
        data4[0] = u8::from_str_radix(&parts[3][0..2], 16).ok()?;
        data4[1] = u8::from_str_radix(&parts[3][2..4], 16).ok()?;
        for i in 0..6 {
            data4[2 + i] = u8::from_str_radix(&parts[4][i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Self {
            data1,
            data2,
            data3,
            data4,
        })
    }

    /// Returns a human-friendly name for standard Windows Power Plans, if recognized.
    pub fn friendly_name(&self) -> &'static str {
        if *self == Self::BALANCED {
            "Balanced"
        } else if *self == Self::HIGH_PERFORMANCE {
            "High Performance"
        } else if *self == Self::POWER_SAVER {
            "Power Saver"
        } else if *self == Self::ULTIMATE_PERFORMANCE {
            "Ultimate Performance"
        } else {
            "Custom"
        }
    }
}

impl fmt::Display for PowerSchemeGuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            self.data1,
            self.data2,
            self.data3,
            self.data4[0],
            self.data4[1],
            self.data4[2],
            self.data4[3],
            self.data4[4],
            self.data4[5],
            self.data4[6],
            self.data4[7],
        )
    }
}

struct LocalAllocGuard {
    ptr: HLOCAL,
}

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                let _ = LocalFree(self.ptr);
            }
            self.ptr = ptr::null_mut();
        }
    }
}

/// Queries the currently active Windows Power Plan GUID via `PowerGetActiveScheme`.
pub fn get_active_power_scheme() -> SysResult<PowerSchemeGuid> {
    let mut guid_ptr: *mut GUID = ptr::null_mut();
    let status = unsafe { PowerGetActiveScheme(ptr::null_mut(), &mut guid_ptr) };
    if status != ERROR_SUCCESS || guid_ptr.is_null() {
        return Err(SysError::Win32 {
            api: "PowerGetActiveScheme",
            code: status,
        });
    }
    let _guard = LocalAllocGuard {
        ptr: guid_ptr as HLOCAL,
    };
    let guid = unsafe { *guid_ptr };
    Ok(PowerSchemeGuid::from_win32(guid))
}

/// Switches the active Windows Power Plan via `PowerSetActiveScheme`.
pub fn set_active_power_scheme(scheme: &PowerSchemeGuid) -> SysResult<()> {
    let raw = scheme.to_win32();
    let status = unsafe { PowerSetActiveScheme(ptr::null_mut(), &raw) };
    if status != ERROR_SUCCESS {
        return Err(SysError::Win32 {
            api: "PowerSetActiveScheme",
            code: status,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::PowerSchemeGuid;

    #[test]
    fn power_scheme_guid_round_trips_and_rejects_utf8() {
        let s = PowerSchemeGuid::BALANCED.to_string();
        assert_eq!(s, "381b4222-f694-41f0-9685-ff5bb260df2e");
        let parsed = PowerSchemeGuid::parse(&s).expect("parse balanced GUID");
        assert_eq!(parsed, PowerSchemeGuid::BALANCED);
        assert_eq!(parsed.friendly_name(), "Balanced");
        assert!(PowerSchemeGuid::parse("381b4222-f694-41f0-😀-ff5bb260df2e").is_none());
        assert!(PowerSchemeGuid::parse("381b4222-f694-41f0-éé-ff5bb260df2e").is_none());
    }
}
