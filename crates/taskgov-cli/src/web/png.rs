//! Minimal `#![forbid(unsafe_code)]` pure-Rust RGBA -> PNG encoder (zero external crates).
//!
//! Encodes small square 16×16–32×32 extracted Windows application icons as valid uncompressed
//! stored-DEFLATE 32-bit RGBA PNG files (`~1.2 KiB` for 16×16) for `wtm web`'s `GET /api/icon`.

/// Encodes a top-down `size × size` `0xAA_RR_GG_BB` pixel buffer into a valid RGBA PNG byte vector.
pub(super) fn encode_rgba_png(size: u32, argb_pixels: &[u32]) -> Option<Vec<u8>> {
    let sz = size as usize;
    if sz == 0 || sz > 64 || argb_pixels.len() < sz * sz {
        return None;
    }

    // Raw PNG scanlines: filter byte `0` (None) followed by `sz * 4` RGBA bytes per row.
    let raw_len = sz * (1 + sz * 4);
    if raw_len > 65_535 {
        return None;
    }
    let mut raw = Vec::with_capacity(raw_len);
    for y in 0..sz {
        raw.push(0u8); // Filter type 0 (None)
        let row = &argb_pixels[y * sz..(y + 1) * sz];
        for &p in row {
            raw.push(((p >> 16) & 0xFF) as u8); // R
            raw.push(((p >> 8) & 0xFF) as u8); // G
            raw.push((p & 0xFF) as u8); // B
            raw.push(((p >> 24) & 0xFF) as u8); // A
        }
    }

    // Zlib stream containing a single final uncompressed DEFLATE block (BTYPE = 00).
    let mut zlib = Vec::with_capacity(raw.len() + 11);
    zlib.push(0x78); // CMF: deflate, 32K window
    zlib.push(0x01); // FLG: check bits so (CMF*256+FLG) % 31 == 0
    zlib.push(0x01); // BFINAL=1, BTYPE=00 (stored)
    let len16 = raw.len() as u16;
    zlib.extend_from_slice(&len16.to_le_bytes());
    zlib.extend_from_slice(&(!len16).to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = Vec::with_capacity(zlib.len() + 64);
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // PNG signature

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&size.to_be_bytes());
    ihdr[4..8].copy_from_slice(&size.to_be_bytes());
    ihdr[8] = 8; // bit depth = 8
    ihdr[9] = 6; // color type = RGBA
    ihdr[10] = 0; // compression = deflate
    ihdr[11] = 0; // filter = adaptive
    ihdr[12] = 0; // interlace = none
    write_chunk(&mut out, b"IHDR", &ihdr);
    write_chunk(&mut out, b"IDAT", &zlib);
    write_chunk(&mut out, b"IEND", &[]);
    Some(out)
}

/// Renders a crisp 20×20 minimalist neutral geometric fallback PNG for kernel/protected processes
/// so `GET /api/icon` always returns HTTP `200 OK` with zero broken images.
pub(super) fn encode_fallback_icon_png() -> Vec<u8> {
    let sz: usize = 20;
    let mut px = vec![0u32; sz * sz];
    let stroke = 0xAA_8A_8F_9E_u32;
    let dot = 0xCC_8A_8F_9E_u32;
    for y in 2..18 {
        for x in 2..18 {
            let on_edge = x == 2 || x == 17 || y == 2 || y == 17;
            let corner = (x <= 3 || x >= 16) && (y <= 3 || y >= 16);
            if on_edge && !corner {
                px[y * sz + x] = stroke;
            }
        }
    }
    for y in 8..12 {
        for x in 8..12 {
            px[y * sz + x] = dot;
        }
    }
    encode_rgba_png(sz as u32, &px).unwrap_or_default()
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32_two(kind, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

fn crc32_two(head: &[u8], body: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in head.iter().chain(body.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_valid_16x16_rgba_png_header_and_trailer() {
        let pixels = vec![0xFF_E8_5B_3Fu32; 16 * 16];
        let png = encode_rgba_png(16, &pixels).expect("encode png");
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
        assert!(png.len() < 1_500);
    }
}
