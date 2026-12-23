//! Safe Rust helpers for `TaskGovSetup`: environment-bound PowerShell execution,
//! Windows `CommandLineToArgvW` quoting, HTTPS/pipe validation, transactional atomic swaps,
//! and pure-Rust FIPS 180-4 SHA-256 verification against `SHA256SUMS.txt`.

use std::fs::{self, File};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Escapes all 5 Windows PowerShell 5.1 single-quote string delimiters
/// (ASCII `'` plus Unicode smart quotes `U+2018`–`U+201B`).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn escape_ps_single(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => {
                out.push(ch);
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// Encodes a constant PowerShell script as UTF-16LE Base64 for `-EncodedCommand`.
pub(crate) fn encode_ps_utf16le_base64(script: &str) -> String {
    let wrapped = format!(
        "[Console]::InputEncoding = [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)\r\n\
         $OutputEncoding = [Console]::OutputEncoding\r\n\
         $ErrorActionPreference = 'Stop'\r\n\
         {script}"
    );
    let mut bytes = Vec::with_capacity(wrapped.len() * 2);
    for unit in wrapped.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    base64_encode(&bytes)
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Runs a constant PowerShell script passing all dynamic inputs strictly through child
/// environment variables (`$env:TASKGOV_*`) — zero dynamic code interpolation.
pub(crate) fn run_hidden_ps_env(script: &str, envs: &[(&str, &str)]) -> Result<String, String> {
    let encoded = encode_ps_utf16le_base64(script);
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
        &encoded,
    ])
    .creation_flags(CREATE_NO_WINDOW);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to start PowerShell: {e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.success() {
        Ok(stdout)
    } else if !stderr.is_empty() {
        let first = stderr
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("System configuration step failed");
        Err(first.to_string())
    } else {
        Err(format!(
            "Configuration step exited with code {:?}",
            output.status.code()
        ))
    }
}

/// Strips redundant trailing path separators and `\.` segments from non-root directory paths
/// (preserving `C:\`), enabling safe Win32 / Windows Installer `[INSTALLDIR].` argument passing.
pub(crate) fn normalize_dir_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let mut trimmed = raw.trim_end_matches(['\\', '/']);
    while let Some(stripped) = trimmed
        .strip_suffix(r"\.")
        .or_else(|| trimmed.strip_suffix("/."))
    {
        trimmed = stripped.trim_end_matches(['\\', '/']);
    }
    if trimmed.is_empty() {
        return path.to_path_buf();
    }
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return PathBuf::from(format!("{trimmed}\\"));
    }
    PathBuf::from(trimmed)
}

/// Quotes one command-line argument using exact Win32 `CommandLineToArgvW` escaping rules:
/// doubles every run of backslashes preceding `"` or the closing quote and escapes `"` as `\"`.
pub(crate) fn quote_win32_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 4);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Strictly validates that `pipe_name` is a safe local Windows Named Pipe (`\\.\pipe\<name>`),
/// defeating arbitrary file overwrite, SMB NTLM leaks (`\\attacker\pipe\...`), and arg injection.
pub(crate) fn validate_local_pipe_name(pipe_name: &str) -> Result<(), String> {
    let Some(suffix) = pipe_name.strip_prefix(r"\\.\pipe\") else {
        return Err(
            "Invalid --pipe endpoint: must start with `\\\\.\\pipe\\` (local machine only)."
                .to_string(),
        );
    };
    if suffix.is_empty() || pipe_name.len() > 256 {
        return Err("Invalid --pipe endpoint length.".to_string());
    }
    if suffix.contains("..")
        || suffix.bytes().any(|b| {
            b < 0x20
                || matches!(
                    b,
                    b'"' | b'\'' | b'/' | b'\\' | b'<' | b'>' | b'|' | b'?' | b'*'
                )
        })
    {
        return Err("Invalid characters in --pipe endpoint name.".to_string());
    }
    Ok(())
}

/// Enforces HTTPS-only remote download URLs (rejects cleartext `http://` and `file://`).
pub(crate) fn validate_https_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") || trimmed.len() <= "https://".len() {
        return Err("Remote download URL must use https://.".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(
            "Remote download URL contains invalid whitespace or control characters.".into(),
        );
    }
    Ok(())
}

/// Derives the sibling `SHA256SUMS.txt` URL from a release binary URL.
pub(crate) fn derive_checksums_url(binary_url: &str) -> Option<String> {
    let base = binary_url.split('?').next().unwrap_or(binary_url);
    let idx = base.rfind('/')?;
    if idx <= "https://".len() {
        return None;
    }
    Some(format!("{}/SHA256SUMS.txt", &base[..idx]))
}

/// Extracts the filename segment from a download URL for `SHA256SUMS.txt` lookup.
pub(crate) fn url_filename(url: &str) -> Option<&str> {
    let base = url.split('?').next().unwrap_or(url);
    let name = base.rsplit('/').next()?;
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// Parses a `SHA256SUMS.txt` document (stripping optional UTF-8 BOM) and returns the expected
/// lowercase 64-hex SHA-256 digest matching `target_name`.
pub(crate) fn lookup_sha256_in_sums(sums_text: &str, target_name: &str) -> Option<String> {
    let cleaned = sums_text.strip_prefix('\u{feff}').unwrap_or(sums_text);
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let Some(raw_hash) = parts.next() else {
            continue;
        };
        let Some(raw_file) = parts.next() else {
            continue;
        };
        let hash = raw_hash.trim().to_ascii_lowercase();
        let file = raw_file
            .trim()
            .trim_start_matches('*')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("");
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && file.eq_ignore_ascii_case(target_name)
        {
            return Some(hash);
        }
    }
    None
}

/// Pure-Rust FIPS 180-4 SHA-256 digest of an in-memory byte slice (zero external crates).
pub(crate) fn sha256_bytes_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize_hex()
}

/// Pure-Rust FIPS 180-4 SHA-256 digest of a file (zero external crates).
pub(crate) fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| format!("Cannot open file for SHA-256: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("Read error during SHA-256: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

pub(crate) fn validate_pe_binary(path: &Path, min_bytes: u64) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("Cannot read binary metadata: {e}"))?;
    if meta.len() < min_bytes {
        return Err("Binary is incomplete or truncated.".to_string());
    }
    let mut f = File::open(path).map_err(|e| format!("Cannot open binary: {e}"))?;
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic)
        .map_err(|e| format!("Cannot verify PE header: {e}"))?;
    if &magic != b"MZ" {
        return Err("File is not a valid Windows executable.".to_string());
    }
    Ok(())
}

/// Atomically replaces `dst` with `src_tmp`, preserving a backup and rolling back `backup -> dst`
/// if moving `src_tmp` into place fails (prevents bricking an existing working installation).
pub(crate) fn atomic_swap_file(
    src_tmp: &Path,
    dst: &Path,
    backup_name: &str,
) -> Result<(), String> {
    let mut moved_backup: Option<PathBuf> = None;
    if dst.exists() {
        if let Some(parent) = dst.parent() {
            let mut backup = parent.join(backup_name);
            if backup.exists() && fs::remove_file(&backup).is_err() {
                let stamp = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                backup = parent.join(format!("{backup_name}.{}.{stamp}", std::process::id()));
            }
            fs::rename(dst, &backup).map_err(|e| {
                format!(
                    "Could not rotate previous binary {} to {}: {e}",
                    dst.display(),
                    backup.display()
                )
            })?;
            moved_backup = Some(backup);
        }
    }
    if let Err(err) = fs::rename(src_tmp, dst) {
        if let Some(backup) = moved_backup {
            let _ = fs::rename(&backup, dst);
        }
        return Err(format!(
            "Could not finalize binary at {} (restored previous version): {err}",
            dst.display()
        ));
    }
    Ok(())
}

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bits: u64,
}

impl Sha256 {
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

    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bits: 0,
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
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
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for (&ki, &wi) in Self::K.iter().zip(w.iter()) {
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
        let next = [a, b, c, d, e, f, g, h];
        for (dst, add) in self.state.iter_mut().zip(next) {
            *dst = dst.wrapping_add(add);
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bits = self.total_bits.wrapping_add((data.len() as u64) * 8);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let blk = self.buf;
                self.compress(&blk);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut blk = [0u8; 64];
            blk.copy_from_slice(&data[..64]);
            self.compress(&blk);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let blk = self.buf;
            self.compress(&blk);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&self.total_bits.to_be_bytes());
        let blk = self.buf;
        self.compress(&blk);

        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write;
            let _ = write!(&mut out, "{word:08x}");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_all_five_powershell_single_quote_delimiters() {
        let input = "a'b\u{2018}c\u{2019}d\u{201A}e\u{201B}f";
        assert_eq!(
            escape_ps_single(input),
            "a''b\u{2018}\u{2018}c\u{2019}\u{2019}d\u{201A}\u{201A}e\u{201B}\u{201B}f"
        );
    }

    #[test]
    fn quotes_win32_args_with_trailing_backslashes_and_embedded_quotes() {
        assert_eq!(quote_win32_arg(r"C:\My TaskGov\"), r#""C:\My TaskGov\\""#);
        assert_eq!(quote_win32_arg(r#"a"b\c\"#), r#""a\"b\c\\""#);
        assert_eq!(
            normalize_dir_path(Path::new(r"C:\My TaskGov\")),
            PathBuf::from(r"C:\My TaskGov")
        );
        assert_eq!(
            normalize_dir_path(Path::new(r"C:\My TaskGov\.")),
            PathBuf::from(r"C:\My TaskGov")
        );
        assert_eq!(normalize_dir_path(Path::new(r"C:\")), PathBuf::from(r"C:\"));
    }

    #[test]
    fn validates_local_pipe_and_https_urls_strictly() {
        assert!(validate_local_pipe_name(r"\\.\pipe\taskgov-rs-v1").is_ok());
        assert!(validate_local_pipe_name(r"C:\Windows\win.ini").is_err());
        assert!(validate_local_pipe_name(r"\\attacker\pipe\x").is_err());
        assert!(validate_local_pipe_name(r#"\\.\pipe\x" --install-dir "C:\evil"#).is_err());
        assert!(validate_https_url(
            "https://github.com/linhlinhlin/taskgov-rs/releases/latest/download/wtm.exe"
        )
        .is_ok());
        assert!(validate_https_url("http://example.com/wtm.exe").is_err());
        assert!(validate_https_url("file:///C:/wtm.exe").is_err());
    }

    #[test]
    fn sha256_matches_nist_vectors_and_parses_bom_checksums() {
        let mut empty = Sha256::new();
        empty.update(b"");
        assert_eq!(
            empty.finalize_hex(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let mut abc = Sha256::new();
        abc.update(b"abc");
        assert_eq!(
            abc.finalize_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let sums = "\u{feff}ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  wtm-windows-x86_64.exe\n";
        assert_eq!(
            lookup_sha256_in_sums(sums, "wtm-windows-x86_64.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }

    #[test]
    fn atomic_swap_rolls_back_previous_binary_when_tmp_rename_fails() {
        let tmp_dir = std::env::temp_dir().join(format!("taskgov_swap_rb_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();

        let dst = tmp_dir.join("wtm.exe");
        let missing_tmp = tmp_dir.join("does_not_exist.tmp.exe");
        fs::write(&dst, b"WORKING_OLD_BINARY").unwrap();

        let err = atomic_swap_file(&missing_tmp, &dst, "wtm.old.exe").unwrap_err();
        assert!(err.contains("restored previous version"));
        assert_eq!(fs::read(&dst).unwrap(), b"WORKING_OLD_BINARY");

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
