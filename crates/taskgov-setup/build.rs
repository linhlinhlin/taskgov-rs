//! Build script for `TaskGovSetup`: optionally embeds a `COMPRESSION_FORMAT_XPRESS_HUFF`
//! compressed `wtm.exe` payload + compile-time FIPS 180-4 SHA-256 digest when
//! `TASKGOV_EMBED_WTM_PATH` is set, enabling a zero-internet single-file offline installer
//! while keeping the default thin `TaskGovSetup.exe` compact (~420 KiB).

use std::env;
use std::fs;
use std::path::PathBuf;

const COMPRESSION_FORMAT_XPRESS_HUFF: u16 = 0x0004;
const COMPRESSION_ENGINE_MAXIMUM: u16 = 0x0100;
const XPRESS_HUFF_MAX: u16 = COMPRESSION_FORMAT_XPRESS_HUFF | COMPRESSION_ENGINE_MAXIMUM;

#[link(name = "ntdll")]
extern "system" {
    fn RtlGetCompressionWorkSpaceSize(
        compression_format_and_engine: u16,
        compress_buffer_work_space_size: *mut u32,
        compress_fragment_work_space_size: *mut u32,
    ) -> i32;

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

fn compress_and_verify(raw: &[u8]) -> Result<Vec<u8>, String> {
    let orig_len = u32::try_from(raw.len()).map_err(|_| "payload exceeds 4 GiB".to_string())?;
    let mut comp_ws_size = 0u32;
    let mut frag_ws_size = 0u32;
    let st = unsafe {
        RtlGetCompressionWorkSpaceSize(XPRESS_HUFF_MAX, &mut comp_ws_size, &mut frag_ws_size)
    };
    if st < 0 {
        return Err(format!(
            "RtlGetCompressionWorkSpaceSize failed: 0x{:08x}",
            st as u32
        ));
    }

    let mut comp_ws = vec![0u8; comp_ws_size as usize];
    let dst_cap = raw
        .len()
        .saturating_add(raw.len() / 8)
        .saturating_add(65536);
    let dst_cap_u32 = u32::try_from(dst_cap).map_err(|_| "dst buffer exceeds 4 GiB".to_string())?;
    let mut compressed = vec![0u8; dst_cap];
    let mut final_comp = 0u32;

    let st = unsafe {
        RtlCompressBuffer(
            XPRESS_HUFF_MAX,
            raw.as_ptr(),
            orig_len,
            compressed.as_mut_ptr(),
            dst_cap_u32,
            4096,
            &mut final_comp,
            comp_ws.as_mut_ptr().cast(),
        )
    };
    if st < 0 {
        return Err(format!("RtlCompressBuffer failed: 0x{:08x}", st as u32));
    }
    compressed.truncate(final_comp as usize);

    // Immediate build-time round-trip verification via `RtlDecompressBufferEx`
    let mut dec_ws = vec![0u8; comp_ws_size.max(frag_ws_size) as usize];
    let mut roundtrip = vec![0u8; raw.len()];
    let mut final_dec = 0u32;
    let st_dec = unsafe {
        RtlDecompressBufferEx(
            COMPRESSION_FORMAT_XPRESS_HUFF,
            roundtrip.as_mut_ptr(),
            orig_len,
            compressed.as_ptr(),
            final_comp,
            &mut final_dec,
            dec_ws.as_mut_ptr().cast(),
        )
    };
    if st_dec < 0 || final_dec != orig_len || roundtrip != raw {
        return Err(format!(
            "XPRESS_HUFF build-time round-trip mismatch (status=0x{:08x}, len={final_dec}/{orig_len})",
            st_dec as u32
        ));
    }
    Ok(compressed)
}

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());

    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for (&ki, &wi) in K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(ki)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (dst, add) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *dst = dst.wrapping_add(add);
        }
    }
    let mut out = String::with_capacity(64);
    for word in state {
        use std::fmt::Write;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

fn fail(msg: &str) -> ! {
    eprintln!("cargo:warning={msg}");
    std::process::exit(1);
}

fn main() {
    println!("cargo:rerun-if-env-changed=TASKGOV_EMBED_WTM_PATH");
    let Some(out_os) = env::var_os("OUT_DIR") else {
        fail("OUT_DIR not set by cargo");
    };
    let out_dir = PathBuf::from(out_os);
    let rs_path = out_dir.join("embedded_payload.rs");

    let raw_env = env::var("TASKGOV_EMBED_WTM_PATH").unwrap_or_default();
    let trimmed = raw_env.trim();
    if trimmed.is_empty() {
        if let Err(e) = fs::write(
            &rs_path,
            "pub const HAS_EMBEDDED_WTM: bool = false;\n\
             pub const EMBEDDED_WTM_ORIG_LEN: usize = 0;\n\
             pub const EMBEDDED_WTM_SHA256: &str = \"\";\n\
             pub const EMBEDDED_WTM_DATA: &[u8] = &[];\n",
        ) {
            fail(&format!("failed writing embedded_payload.rs stub: {e}"));
        }
        return;
    }

    let bin_path = PathBuf::from(trimmed);
    println!("cargo:rerun-if-changed={}", bin_path.display());
    let raw = match fs::read(&bin_path) {
        Ok(b) => b,
        Err(e) => fail(&format!(
            "failed reading TASKGOV_EMBED_WTM_PATH `{trimmed}`: {e}"
        )),
    };
    if raw.len() < 500_000 || !raw.starts_with(b"MZ") {
        fail(&format!(
            "TASKGOV_EMBED_WTM_PATH `{trimmed}` is not a valid Windows PE executable ({} bytes)",
            raw.len()
        ));
    }

    let sha256 = sha256_hex(&raw);
    let compressed = match compress_and_verify(&raw) {
        Ok(c) => c,
        Err(e) => fail(&format!("compress wtm.exe with XPRESS_HUFF failed: {e}")),
    };
    let payload_path = out_dir.join("embedded_wtm.xhuf");
    if let Err(e) = fs::write(&payload_path, &compressed) {
        fail(&format!("failed writing embedded_wtm.xhuf: {e}"));
    }

    let generated = format!(
        "pub const HAS_EMBEDDED_WTM: bool = true;\n\
         pub const EMBEDDED_WTM_ORIG_LEN: usize = {};\n\
         pub const EMBEDDED_WTM_SHA256: &str = \"{}\";\n\
         pub const EMBEDDED_WTM_DATA: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/embedded_wtm.xhuf\"));\n",
        raw.len(),
        sha256
    );
    if let Err(e) = fs::write(&rs_path, generated) {
        fail(&format!("failed writing embedded_payload.rs: {e}"));
    }
}
