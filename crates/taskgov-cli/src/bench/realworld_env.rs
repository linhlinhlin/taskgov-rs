//! Environment discovery, descendant-PID scoping, process-tree cleanup, and offline Rust
//! stress-workspace synthesis for Suite 6 (`realworld`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use taskgov_core::ProcessSnapshot;

pub(super) fn collect_descendant_pids(procs: &[ProcessSnapshot], roots: &[u32]) -> HashSet<u32> {
    let mut children_map: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in procs {
        if p.parent_pid != 0 && p.parent_pid != p.identity.pid {
            children_map
                .entry(p.parent_pid)
                .or_default()
                .push(p.identity.pid);
        }
    }
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    for &r in roots {
        if r != 0 && visited.insert(r) {
            queue.push_back(r);
        }
    }
    while let Some(pid) = queue.pop_front() {
        if let Some(kids) = children_map.get(&pid) {
            for &kid in kids {
                if visited.insert(kid) {
                    queue.push_back(kid);
                }
            }
        }
    }
    visited
}

pub(super) fn kill_process_tree(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub(super) fn discover_cargo_binary() -> Option<PathBuf> {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("cargo.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        let cand = PathBuf::from(home)
            .join(".cargo")
            .join("bin")
            .join("cargo.exe");
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

pub(super) fn detect_cargo_toolchain_arg(cargo_bin: &Path) -> Option<String> {
    let rustc_bin = cargo_bin
        .parent()
        .map(|d| d.join("rustc.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("rustc.exe"));
    if let Ok(st) = Command::new(&rustc_bin)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        if st.success() {
            return None;
        }
    }

    let rustup_bin = cargo_bin
        .parent()
        .map(|d| d.join("rustup.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("rustup.exe"));
    if let Ok(out) = Command::new(&rustup_bin)
        .args(["toolchain", "list"])
        .output()
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let mut candidates: Vec<String> = text
                .lines()
                .filter_map(|line| line.split_whitespace().next())
                .map(str::to_string)
                .collect();
            candidates.reverse();
            for tc in candidates {
                let plus = format!("+{tc}");
                if let Ok(st) = Command::new(&rustc_bin)
                    .args([plus.as_str(), "--version"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                {
                    if st.success() {
                        return Some(plus);
                    }
                }
            }
        }
    }
    None
}

pub(super) fn discover_ffmpeg_binary() -> Option<PathBuf> {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("ffmpeg.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let winget = PathBuf::from(local)
            .join("Microsoft")
            .join("WinGet")
            .join("Packages");
        if let Ok(entries) = fs::read_dir(&winget) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.contains("ffmpeg") {
                    if let Some(found) = find_file_recursive(&entry.path(), "ffmpeg.exe", 4) {
                        return Some(found);
                    }
                }
            }
        }
    }
    None
}

fn find_file_recursive(dir: &Path, filename: &str, max_depth: usize) -> Option<PathBuf> {
    if max_depth == 0 {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if path
                .file_name()
                .map(|n| n.to_string_lossy().eq_ignore_ascii_case(filename))
                .unwrap_or(false)
            {
                return Some(path);
            }
        } else if path.is_dir() {
            if let Some(found) = find_file_recursive(&path, filename, max_depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

/// Generates a clean, zero-dependency 8-crate offline Rust workspace in `%TEMP%` so
/// `cargo build --release -j 8` launches 8 genuine parallel `rustc.exe` LLVM compilation jobs.
pub(super) fn create_offline_rust_stress_workspace() -> Result<PathBuf, Box<dyn std::error::Error>>
{
    let dir = std::env::temp_dir().join(format!("taskgov_rw_bench_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;

    let mut members = String::new();
    for i in 0..8 {
        members.push_str(&format!("    \"worker_{i}\",\n"));
        let crate_dir = dir.join(format!("worker_{i}"));
        let src_dir = crate_dir.join("src");
        fs::create_dir_all(&src_dir)?;
        fs::write(
            crate_dir.join("Cargo.toml"),
            format!("[package]\nname = \"worker_{i}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        )?;

        let mut src = String::with_capacity(8192);
        src.push_str("#![allow(dead_code)]\n");
        src.push_str("pub fn poly_eval<const N: usize>(seed: u64, arr: &[u64; N]) -> u64 {\n");
        src.push_str("    let mut acc = seed ^ 0x9E37_79B9_7F4A_7C15;\n");
        src.push_str("    for (i, &v) in arr.iter().enumerate() {\n");
        src.push_str(
            "        acc = acc.wrapping_mul(6364136223846793005).wrapping_add(v ^ (i as u64));\n",
        );
        src.push_str("        acc = acc.rotate_left(((i % 29) + 1) as u32);\n");
        src.push_str("    }\n");
        src.push_str("    acc\n}\n\n");
        for k in 0..56 {
            let n = 16 + (k % 12) * 4;
            src.push_str(&format!(
                "#[inline(never)]\npub fn kernel_{i}_{k}(x: u64) -> u64 {{\n    let mut buf = [0u64; {n}];\n    for (idx, slot) in buf.iter_mut().enumerate() {{\n        *slot = x.wrapping_mul({m}).wrapping_add(idx as u64);\n    }}\n    let a = poly_eval(x ^ {c}, &buf);\n    buf.iter().rev().fold(a, |acc, &v| acc.rotate_right(7) ^ v.wrapping_mul(31))\n}}\n",
                m = 131 + k * 17 + i * 7,
                c = 0x1000 + k * 97 + i * 13
            ));
        }
        src.push_str("pub fn entry(x: u64) -> u64 {\n    let mut s = x;\n");
        for k in 0..56 {
            src.push_str(&format!("    s ^= kernel_{i}_{k}(s);\n"));
        }
        src.push_str("    s\n}\n");
        fs::write(src_dir.join("lib.rs"), src)?;
    }

    fs::write(
        dir.join("Cargo.toml"),
        format!("[workspace]\nresolver = \"2\"\nmembers = [\n{members}]\n"),
    )?;
    Ok(dir)
}
