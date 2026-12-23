//! Zero-`GetDIBits` uncompressed 24-bit BMP serializer for `PersistentBackBuffer`.

use std::fs::File;
use std::io::Write;
use std::path::Path;

use windows_sys::Win32::Graphics::Gdi::GdiFlush;

use super::gdi::PersistentBackBuffer;
use crate::{SysError, SysResult};

/// Packs the persistent top-down 32-bit `BGRA` DIB directly into an uncompressed 24-bit BMP file
/// with zero `GetDIBits` syscall overhead.
pub(super) fn write_dib_bmp_from_backbuffer(
    bb: &PersistentBackBuffer,
    path: &Path,
) -> SysResult<()> {
    unsafe {
        let _ = GdiFlush();
    }
    let w = bb.width.max(1) as usize;
    let h = bb.height.max(1) as usize;
    let row_bytes = w.checked_mul(3).ok_or(SysError::InvalidHandle {
        api: "write_dib_bmp(width_overflow)",
    })?;
    let row_stride = row_bytes
        .div_ceil(4)
        .checked_mul(4)
        .ok_or(SysError::InvalidHandle {
            api: "write_dib_bmp(stride_overflow)",
        })?;
    let pixel_bytes = row_stride.checked_mul(h).ok_or(SysError::InvalidHandle {
        api: "write_dib_bmp(size_overflow)",
    })?;
    let pixel_bytes_u32 = u32::try_from(pixel_bytes).map_err(|_| SysError::InvalidHandle {
        api: "write_dib_bmp(u32_overflow)",
    })?;
    let file_size = 54u32
        .checked_add(pixel_bytes_u32)
        .ok_or(SysError::InvalidHandle {
            api: "write_dib_bmp(file_size_overflow)",
        })?;

    let src = bb.pixels();
    let mut out = vec![0u8; pixel_bytes];
    for y in 0..h {
        // Flip top-down DIB to standard bottom-up 24-bit BMP row order.
        let src_row = (h - 1 - y) * w;
        let dst_row = y * row_stride;
        for x in 0..w {
            let p = src[src_row + x];
            let di = dst_row + x * 3;
            out[di] = (p & 0xFF) as u8;
            out[di + 1] = ((p >> 8) & 0xFF) as u8;
            out[di + 2] = ((p >> 16) & 0xFF) as u8;
        }
    }

    let mut header = [0u8; 54];
    header[0..2].copy_from_slice(b"BM");
    header[2..6].copy_from_slice(&file_size.to_le_bytes());
    header[10..14].copy_from_slice(&54u32.to_le_bytes());
    header[14..18].copy_from_slice(&40u32.to_le_bytes());
    header[18..22].copy_from_slice(&(w as i32).to_le_bytes());
    header[22..26].copy_from_slice(&(h as i32).to_le_bytes());
    header[26..28].copy_from_slice(&1u16.to_le_bytes());
    header[28..30].copy_from_slice(&24u16.to_le_bytes());
    header[34..38].copy_from_slice(&pixel_bytes_u32.to_le_bytes());

    let mut f = File::create(path).map_err(|_| SysError::InvalidHandle {
        api: "File::create(bmp_screenshot)",
    })?;
    f.write_all(&header)
        .and_then(|()| f.write_all(&out))
        .map_err(|_| SysError::InvalidHandle {
            api: "File::write_all(bmp_screenshot)",
        })?;
    Ok(())
}
