//! Task Manager-grade application grouping, parent-child process tree flattening, friendly
//! application display names, category filtering, and bounded lazy executable metadata caches
//! for `wtm gui` (`#![forbid(unsafe_code)]`).

use std::collections::{BTreeMap, HashMap, HashSet};

use taskgov_core::{
    build_process_tree, LatencyClass, ProcessIdentity, ProcessSnapshot, ProcessTreeNode,
};
use taskgov_sys::{query_exe_file_description, query_process_image_path};

use super::theme::{GuiSort, ProcCategoryFilter, ProcViewMode};

const MAX_PATH_CACHE: usize = 256;
const MAX_DESC_CACHE: usize = 128;

/// Stable 64-bit FNV-1a identifier for a normalized app-group key so `HitTarget` remains `Copy`
/// and clicking a group header never drifts with positional row indices.
pub(super) fn group_key_id(key: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in key.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// High-level Task Manager process category (Apps vs Background vs System).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProcCategory {
    App,
    Background,
    System,
}

/// Bounded lazy metadata cache resolving `.exe` paths and PE `FileDescription` only for visible
/// rows so steady-state CPU/RAM stay well below the `< 1% CPU / < 35 MiB RSS` ceiling.
#[derive(Default)]
pub(super) struct ProcessMetaCache {
    paths: HashMap<ProcessIdentity, Option<String>>,
    path_order: Vec<ProcessIdentity>,
    descriptions: HashMap<String, Option<String>>,
    desc_order: Vec<String>,
}

impl ProcessMetaCache {
    /// Resolves and caches the executable path for a process (`p.image_path` reused if present).
    pub(super) fn resolve_path(&mut self, p: &ProcessSnapshot) -> Option<String> {
        if let Some(ref existing) = p.image_path {
            return Some(existing.clone());
        }
        if let Some(cached) = self.paths.get(&p.identity) {
            return cached.clone();
        }
        if self.path_order.len() >= MAX_PATH_CACHE {
            let old = self.path_order.remove(0);
            self.paths.remove(&old);
        }
        let queried = query_process_image_path(p.identity.pid);
        self.path_order.push(p.identity);
        self.paths.insert(p.identity, queried.clone());
        queried
    }

    /// Reads an already-cached path without issuing any Win32 syscall (safe during `&self` render).
    pub(super) fn cached_path<'a>(&'a self, p: &'a ProcessSnapshot) -> Option<&'a str> {
        if let Some(ref existing) = p.image_path {
            return Some(existing.as_str());
        }
        self.paths.get(&p.identity).and_then(|o| o.as_deref())
    }

    /// Resolves and caches PE `FileDescription` only for unknown executables not in the curated map.
    pub(super) fn resolve_description(
        &mut self,
        exe_name: &str,
        path: Option<&str>,
    ) -> Option<String> {
        if let Some(curated) = curated_friendly_name(exe_name) {
            return Some(curated.to_string());
        }
        let path = path?;
        let key = path.to_ascii_lowercase();
        if let Some(cached) = self.descriptions.get(&key) {
            return cached.clone();
        }
        if self.desc_order.len() >= MAX_DESC_CACHE {
            let old = self.desc_order.remove(0);
            self.descriptions.remove(&old);
        }
        let desc = query_exe_file_description(path);
        self.desc_order.push(key.clone());
        self.descriptions.insert(key, desc.clone());
        desc
    }

    /// Returns a friendly human-readable app name without issuing syscalls (`&self` render-safe).
    pub(super) fn friendly_name(&self, exe_name: &str, path: Option<&str>) -> String {
        if let Some(curated) = curated_friendly_name(exe_name) {
            return curated.to_string();
        }
        if let Some(p) = path {
            if let Some(Some(desc)) = self.descriptions.get(&p.to_ascii_lowercase()) {
                return desc.clone();
            }
        }
        fallback_stem_title(exe_name)
    }

    /// Lazily warms paths and descriptions for up to `limit` visible processes.
    pub(super) fn warm_visible(&mut self, procs: &[&ProcessSnapshot], limit: usize) {
        for p in procs.iter().take(limit) {
            let path = self.resolve_path(p);
            let _ = self.resolve_description(&p.name, path.as_deref());
        }
    }
}

/// Curated zero-syscall friendly names for common Windows, browser, creative, and developer apps.
pub(super) fn curated_friendly_name(exe_name: &str) -> Option<&'static str> {
    match exe_name.trim().to_ascii_lowercase().as_str() {
        "chrome.exe" => Some("Google Chrome"),
        "msedge.exe" => Some("Microsoft Edge"),
        "firefox.exe" => Some("Mozilla Firefox"),
        "brave.exe" => Some("Brave Browser"),
        "opera.exe" => Some("Opera Browser"),
        "arc.exe" => Some("Arc Browser"),
        "code.exe" => Some("Visual Studio Code"),
        "cursor.exe" => Some("Cursor"),
        "antigravity.exe" => Some("Antigravity"),
        "devenv.exe" => Some("Visual Studio"),
        "idea64.exe" => Some("IntelliJ IDEA"),
        "explorer.exe" => Some("Windows Explorer"),
        "wtm.exe" | "taskgov.exe" | "taskgov-rs.exe" => Some("TaskGov"),
        "taskmgr.exe" => Some("Task Manager"),
        "windowsterminal.exe" => Some("Windows Terminal"),
        "powershell.exe" => Some("Windows PowerShell"),
        "pwsh.exe" => Some("PowerShell"),
        "cmd.exe" => Some("Command Prompt"),
        "notepad.exe" => Some("Notepad"),
        "discord.exe" => Some("Discord"),
        "spotify.exe" => Some("Spotify"),
        "steam.exe" | "steamwebhelper.exe" => Some("Steam"),
        "zalo.exe" => Some("Zalo"),
        "telegram.exe" => Some("Telegram"),
        "slack.exe" => Some("Slack"),
        "ms-teams.exe" | "teams.exe" => Some("Microsoft Teams"),
        "obsidian.exe" => Some("Obsidian"),
        "figma.exe" => Some("Figma"),
        "blender.exe" => Some("Blender"),
        "obs64.exe" => Some("OBS Studio"),
        "vlc.exe" => Some("VLC Media Player"),
        "onedrive.exe" => Some("Microsoft OneDrive"),
        "node.exe" => Some("Node.js"),
        "python.exe" | "pythonw.exe" => Some("Python"),
        "cargo.exe" => Some("Cargo"),
        "rustc.exe" => Some("Rust Compiler"),
        "git.exe" => Some("Git"),
        "docker.exe" | "docker desktop.exe" => Some("Docker Desktop"),
        "svchost.exe" => Some("Service Host"),
        "dwm.exe" => Some("Desktop Window Manager"),
        "csrss.exe" => Some("Client Server Runtime"),
        "lsass.exe" => Some("Local Security Authority"),
        "services.exe" => Some("Services & Controller App"),
        "wininit.exe" => Some("Windows Start-Up App"),
        "winlogon.exe" => Some("Windows Logon App"),
        "smss.exe" => Some("Windows Session Manager"),
        "system" => Some("NT Kernel & System"),
        "system idle process" => Some("System Idle Process"),
        "registry" => Some("Windows Registry"),
        "memory compression" => Some("Memory Compression"),
        "msmpeng.exe" => Some("Windows Defender"),
        "securityhealthservice.exe" => Some("Windows Security Health"),
        "audiodg.exe" => Some("Windows Audio Graph"),
        "fontdrvhost.exe" => Some("Font Driver Host"),
        "searchhost.exe" => Some("Windows Search"),
        "searchindexer.exe" => Some("Windows Search Indexer"),
        "runtimebroker.exe" => Some("Runtime Broker"),
        "startmenuexperiencehost.exe" => Some("Start Menu"),
        "shellexperiencehost.exe" => Some("Windows Shell Experience"),
        "textinputhost.exe" => Some("Windows Input Experience"),
        "sihost.exe" => Some("Shell Infrastructure Host"),
        "taskhostw.exe" => Some("Host Process for Windows Tasks"),
        "dllhost.exe" => Some("COM Surrogate"),
        "conhost.exe" => Some("Console Window Host"),
        "openconsole.exe" => Some("OpenConsole"),
        "ctfmon.exe" => Some("CTF Loader"),
        "spoolsv.exe" => Some("Print Spooler"),
        "wmiprvse.exe" => Some("WMI Provider Host"),
        "tiworker.exe" => Some("Windows Modules Installer"),
        "widgets.exe" | "widgetservice.exe" => Some("Windows Widgets"),
        "phoneexperiencehost.exe" => Some("Phone Link"),
        "nvcontainer.exe" => Some("NVIDIA Container"),
        "lsaiso.exe" => Some("Credential Guard & Key Isolation"),
        _ => None,
    }
}

fn fallback_stem_title(exe_name: &str) -> String {
    let trimmed = exe_name.trim();
    let stem = trimmed
        .strip_suffix(".exe")
        .or_else(|| trimmed.strip_suffix(".EXE"))
        .unwrap_or(trimmed);
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
        }
        _ => stem.to_string(),
    }
}

/// Classifies a process into `App`, `Background`, or `System` for Task Manager category pills.
pub(super) fn classify_category(p: &ProcessSnapshot) -> ProcCategory {
    let lower = p.name.trim().to_ascii_lowercase();
    if p.identity.pid <= 4
        || p.session_id == 0
        || matches!(
            lower.as_str(),
            "system"
                | "system idle process"
                | "registry"
                | "memory compression"
                | "smss.exe"
                | "csrss.exe"
                | "wininit.exe"
                | "winlogon.exe"
                | "services.exe"
                | "lsass.exe"
                | "lsaiso.exe"
                | "dwm.exe"
                | "svchost.exe"
                | "fontdrvhost.exe"
                | "audiodg.exe"
                | "msmpeng.exe"
                | "spoolsv.exe"
                | "wmiprvse.exe"
                | "searchindexer.exe"
                | "tiworker.exe"
        )
    {
        return ProcCategory::System;
    }
    if p.is_foreground
        || matches!(
            lower.as_str(),
            "chrome.exe"
                | "msedge.exe"
                | "firefox.exe"
                | "brave.exe"
                | "opera.exe"
                | "arc.exe"
                | "code.exe"
                | "cursor.exe"
                | "antigravity.exe"
                | "devenv.exe"
                | "idea64.exe"
                | "explorer.exe"
                | "wtm.exe"
                | "taskgov.exe"
                | "windowsterminal.exe"
                | "powershell.exe"
                | "pwsh.exe"
                | "cmd.exe"
                | "notepad.exe"
                | "discord.exe"
                | "spotify.exe"
                | "steam.exe"
                | "zalo.exe"
                | "telegram.exe"
                | "slack.exe"
                | "ms-teams.exe"
                | "teams.exe"
                | "obsidian.exe"
                | "figma.exe"
                | "blender.exe"
                | "obs64.exe"
                | "vlc.exe"
                | "docker desktop.exe"
                | "taskmgr.exe"
        )
    {
        return ProcCategory::App;
    }
    ProcCategory::Background
}

/// One visual row inside the Processes table (either an aggregated multi-instance App Group
/// header or an individual process row, optionally indented under a group or parent in Tree mode).
#[derive(Debug, Clone)]
pub(super) struct DisplayRow {
    pub(super) is_group: bool,
    pub(super) group_key: String,
    pub(super) expanded: bool,
    pub(super) count: usize,
    pub(super) indent: u8,
    pub(super) identity: ProcessIdentity,
    pub(super) pid: u32,
    pub(super) friendly_name: String,
    pub(super) exe_name: String,
    pub(super) image_path: String,
    pub(super) cpu_percent: f32,
    pub(super) working_set_bytes: u64,
    pub(super) io_bps: u64,
    pub(super) is_foreground: bool,
    pub(super) is_high_load: bool,
    pub(super) is_restrained: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_display_rows(
    processes: &[ProcessSnapshot],
    meta: &ProcessMetaCache,
    view_mode: ProcViewMode,
    category: ProcCategoryFilter,
    sort_by: GuiSort,
    query: &str,
    expanded_groups: &HashSet<String>,
    manual_restrained_pids: &[u32],
) -> Vec<DisplayRow> {
    let q = query.trim().to_ascii_lowercase();
    let filtered: Vec<&ProcessSnapshot> = processes
        .iter()
        .filter(|p| {
            let is_high = p.cpu_percent >= 25.0 || p.lavd.class == LatencyClass::BatchHog;
            let is_res = manual_restrained_pids.contains(&p.identity.pid);
            let cat_ok = match category {
                ProcCategoryFilter::All => true,
                ProcCategoryFilter::Apps => classify_category(p) == ProcCategory::App,
                ProcCategoryFilter::Background => classify_category(p) != ProcCategory::App,
                ProcCategoryFilter::HighLoad => is_high || is_res,
            };
            if !cat_ok {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            let path = meta.cached_path(p);
            let friendly = meta.friendly_name(&p.name, path).to_ascii_lowercase();
            p.name.to_ascii_lowercase().contains(&q)
                || friendly.contains(&q)
                || p.identity.pid.to_string().contains(&q)
        })
        .collect();

    match view_mode {
        ProcViewMode::Flat => {
            let mut items = filtered;
            sort_proc_refs(&mut items, sort_by);
            items
                .into_iter()
                .map(|p| row_from_proc(p, meta, 0, manual_restrained_pids))
                .collect()
        }
        ProcViewMode::Tree => {
            let owned: Vec<ProcessSnapshot> = filtered.into_iter().cloned().collect();
            let by_pid: BTreeMap<u32, &ProcessSnapshot> =
                owned.iter().map(|p| (p.identity.pid, p)).collect();
            let forest = build_process_tree(&owned);
            let mut out = Vec::with_capacity(owned.len());
            fn push_tree(
                node: &ProcessTreeNode,
                depth: u8,
                by_pid: &BTreeMap<u32, &ProcessSnapshot>,
                meta: &ProcessMetaCache,
                restrained: &[u32],
                out: &mut Vec<DisplayRow>,
            ) {
                if let Some(p) = by_pid.get(&node.pid) {
                    out.push(row_from_proc(p, meta, depth.min(5), restrained));
                }
                for child in &node.children {
                    push_tree(
                        child,
                        depth.saturating_add(1),
                        by_pid,
                        meta,
                        restrained,
                        out,
                    );
                }
            }
            for root in &forest {
                push_tree(root, 0, &by_pid, meta, manual_restrained_pids, &mut out);
            }
            out
        }
        ProcViewMode::Grouped => {
            let mut buckets: BTreeMap<String, Vec<&ProcessSnapshot>> = BTreeMap::new();
            for p in filtered {
                buckets
                    .entry(p.name.to_ascii_lowercase())
                    .or_default()
                    .push(p);
            }
            struct GroupBucket<'a> {
                key: String,
                procs: Vec<&'a ProcessSnapshot>,
                total_cpu: f32,
                total_rss: u64,
                total_io: u64,
                has_fg: bool,
                has_high: bool,
                has_res: bool,
                rep_identity: ProcessIdentity,
                rep_pid: u32,
                rep_exe: String,
                rep_friendly: String,
                rep_path: String,
            }
            let mut groups: Vec<GroupBucket<'_>> = buckets
                .into_iter()
                .map(|(key, mut procs)| {
                    sort_proc_refs(&mut procs, sort_by);
                    let rep = procs[0];
                    let total_cpu: f32 = procs.iter().map(|p| p.cpu_percent).sum();
                    let total_rss: u64 = procs
                        .iter()
                        .fold(0u64, |acc, p| acc.saturating_add(p.working_set_bytes));
                    let total_io: u64 = procs.iter().fold(0u64, |acc, p| {
                        acc.saturating_add(
                            p.io_read_bytes_per_sec
                                .saturating_add(p.io_write_bytes_per_sec),
                        )
                    });
                    let has_fg = procs.iter().any(|p| p.is_foreground);
                    let has_high = total_cpu >= 25.0
                        || procs.iter().any(|p| p.lavd.class == LatencyClass::BatchHog);
                    let has_res = procs
                        .iter()
                        .any(|p| manual_restrained_pids.contains(&p.identity.pid));
                    let rep_path = procs
                        .iter()
                        .find_map(|p| meta.cached_path(p))
                        .unwrap_or("")
                        .to_string();
                    let rep_friendly = meta.friendly_name(
                        &rep.name,
                        if rep_path.is_empty() {
                            None
                        } else {
                            Some(rep_path.as_str())
                        },
                    );
                    GroupBucket {
                        key,
                        procs,
                        total_cpu,
                        total_rss,
                        total_io,
                        has_fg,
                        has_high,
                        has_res,
                        rep_identity: rep.identity,
                        rep_pid: rep.identity.pid,
                        rep_exe: rep.name.clone(),
                        rep_friendly,
                        rep_path,
                    }
                })
                .collect();

            match sort_by {
                GuiSort::Cpu => groups.sort_by(|a, b| {
                    b.total_cpu
                        .total_cmp(&a.total_cpu)
                        .then_with(|| b.total_rss.cmp(&a.total_rss))
                        .then_with(|| a.key.cmp(&b.key))
                        .then_with(|| a.rep_pid.cmp(&b.rep_pid))
                }),
                GuiSort::Memory => groups.sort_by(|a, b| {
                    b.total_rss
                        .cmp(&a.total_rss)
                        .then_with(|| b.total_cpu.total_cmp(&a.total_cpu))
                        .then_with(|| a.key.cmp(&b.key))
                        .then_with(|| a.rep_pid.cmp(&b.rep_pid))
                }),
                GuiSort::DiskIo => groups.sort_by(|a, b| {
                    b.total_io
                        .cmp(&a.total_io)
                        .then_with(|| b.total_cpu.total_cmp(&a.total_cpu))
                        .then_with(|| b.total_rss.cmp(&a.total_rss))
                        .then_with(|| a.key.cmp(&b.key))
                        .then_with(|| a.rep_pid.cmp(&b.rep_pid))
                }),
                GuiSort::Pid => {
                    groups.sort_by(|a, b| a.rep_pid.cmp(&b.rep_pid).then_with(|| a.key.cmp(&b.key)))
                }
                GuiSort::Name => groups.sort_by(|a, b| {
                    a.rep_friendly
                        .to_ascii_lowercase()
                        .cmp(&b.rep_friendly.to_ascii_lowercase())
                        .then_with(|| a.key.cmp(&b.key))
                        .then_with(|| a.rep_pid.cmp(&b.rep_pid))
                }),
            }

            let mut out = Vec::with_capacity(groups.len() * 2);
            for g in groups {
                if g.procs.len() == 1 {
                    out.push(row_from_proc(g.procs[0], meta, 0, manual_restrained_pids));
                } else {
                    let expanded = expanded_groups.contains(&g.key);
                    out.push(DisplayRow {
                        is_group: true,
                        group_key: g.key.clone(),
                        expanded,
                        count: g.procs.len(),
                        indent: 0,
                        identity: g.rep_identity,
                        pid: g.rep_pid,
                        friendly_name: g.rep_friendly,
                        exe_name: g.rep_exe,
                        image_path: g.rep_path,
                        cpu_percent: g.total_cpu,
                        working_set_bytes: g.total_rss,
                        io_bps: g.total_io,
                        is_foreground: g.has_fg,
                        is_high_load: g.has_high,
                        is_restrained: g.has_res,
                    });
                    if expanded {
                        for child in g.procs {
                            out.push(row_from_proc(child, meta, 1, manual_restrained_pids));
                        }
                    }
                }
            }
            out
        }
    }
}

fn row_from_proc(
    p: &ProcessSnapshot,
    meta: &ProcessMetaCache,
    indent: u8,
    restrained: &[u32],
) -> DisplayRow {
    let path = meta.cached_path(p).unwrap_or("");
    let friendly = meta.friendly_name(&p.name, if path.is_empty() { None } else { Some(path) });
    DisplayRow {
        is_group: false,
        group_key: p.name.to_ascii_lowercase(),
        expanded: false,
        count: 1,
        indent,
        identity: p.identity,
        pid: p.identity.pid,
        friendly_name: friendly,
        exe_name: p.name.clone(),
        image_path: path.to_string(),
        cpu_percent: p.cpu_percent,
        working_set_bytes: p.working_set_bytes,
        io_bps: p
            .io_read_bytes_per_sec
            .saturating_add(p.io_write_bytes_per_sec),
        is_foreground: p.is_foreground,
        is_high_load: p.cpu_percent >= 25.0 || p.lavd.class == LatencyClass::BatchHog,
        is_restrained: restrained.contains(&p.identity.pid),
    }
}

fn sort_proc_refs(items: &mut [&ProcessSnapshot], sort_by: GuiSort) {
    match sort_by {
        GuiSort::Cpu => items.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
                .then_with(|| a.identity.pid.cmp(&b.identity.pid))
        }),
        GuiSort::Memory => items.sort_by(|a, b| {
            b.working_set_bytes
                .cmp(&a.working_set_bytes)
                .then_with(|| b.cpu_percent.total_cmp(&a.cpu_percent))
                .then_with(|| a.identity.pid.cmp(&b.identity.pid))
        }),
        GuiSort::DiskIo => items.sort_by(|a, b| {
            let da = a
                .io_read_bytes_per_sec
                .saturating_add(a.io_write_bytes_per_sec);
            let db = b
                .io_read_bytes_per_sec
                .saturating_add(b.io_write_bytes_per_sec);
            db.cmp(&da)
                .then_with(|| b.cpu_percent.total_cmp(&a.cpu_percent))
                .then_with(|| b.working_set_bytes.cmp(&a.working_set_bytes))
                .then_with(|| a.identity.pid.cmp(&b.identity.pid))
        }),
        GuiSort::Pid => items.sort_by_key(|p| p.identity.pid),
        GuiSort::Name => items.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.identity.pid.cmp(&b.identity.pid))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use taskgov_core::LavdTelemetry;

    fn mk(pid: u32, name: &str, cpu: f32, rss: u64) -> ProcessSnapshot {
        ProcessSnapshot {
            identity: ProcessIdentity {
                pid,
                creation_time_100ns: 100 + pid as i64,
            },
            parent_pid: 4,
            name: name.into(),
            image_path: None,
            session_id: 1,
            base_priority: 8,
            cpu_percent: cpu,
            gpu_percent: 0.0,
            gpu_dedicated_bytes: 0,
            gpu_shared_bytes: 0,
            working_set_bytes: rss,
            peak_working_set_bytes: rss,
            private_bytes: rss / 2,
            page_fault_count: 0,
            page_fault_rate_per_sec: 0.0,
            handle_count: 20,
            thread_count: 4,
            thread_states: taskgov_core::ThreadStateSummary::default(),
            io_read_bytes_per_sec: 0,
            io_write_bytes_per_sec: 0,
            is_foreground: false,
            lavd: LavdTelemetry::default(),
            threads: Vec::new(),
        }
    }

    #[test]
    fn grouped_mode_aggregates_and_expands_children_deterministically() {
        let procs = vec![
            mk(10, "chrome.exe", 6.0, 200_000_000),
            mk(11, "chrome.exe", 4.0, 150_000_000),
            mk(20, "notepad.exe", 1.0, 30_000_000),
        ];
        let meta = ProcessMetaCache::default();
        let empty = HashSet::new();
        let collapsed = build_display_rows(
            &procs,
            &meta,
            ProcViewMode::Grouped,
            ProcCategoryFilter::All,
            GuiSort::Cpu,
            "",
            &empty,
            &[],
        );
        assert_eq!(collapsed.len(), 2);
        assert!(collapsed[0].is_group);
        assert_eq!(collapsed[0].friendly_name, "Google Chrome");
        assert_eq!(collapsed[0].count, 2);
        assert!((collapsed[0].cpu_percent - 10.0).abs() < 0.01);

        let mut exp = HashSet::new();
        exp.insert("chrome.exe".into());
        let expanded = build_display_rows(
            &procs,
            &meta,
            ProcViewMode::Grouped,
            ProcCategoryFilter::All,
            GuiSort::Cpu,
            "",
            &exp,
            &[],
        );
        assert_eq!(expanded.len(), 4);
        assert_eq!(expanded[1].indent, 1);
        assert_eq!(expanded[2].indent, 1);
    }

    #[test]
    fn grouped_disk_io_ties_remain_100_percent_deterministic() {
        let procs = vec![
            mk(40, "zeta.exe", 0.0, 10_000),
            mk(10, "alpha.exe", 0.0, 10_000),
            mk(20, "beta.exe", 0.0, 10_000),
            mk(30, "gamma.exe", 0.0, 10_000),
        ];
        let meta = ProcessMetaCache::default();
        let empty = HashSet::new();
        let baseline: Vec<u32> = build_display_rows(
            &procs,
            &meta,
            ProcViewMode::Grouped,
            ProcCategoryFilter::All,
            GuiSort::DiskIo,
            "",
            &empty,
            &[],
        )
        .into_iter()
        .map(|r| r.pid)
        .collect();
        for _ in 0..8 {
            let next: Vec<u32> = build_display_rows(
                &procs,
                &meta,
                ProcViewMode::Grouped,
                ProcCategoryFilter::All,
                GuiSort::DiskIo,
                "",
                &empty,
                &[],
            )
            .into_iter()
            .map(|r| r.pid)
            .collect();
            assert_eq!(baseline, next);
        }
        assert_eq!(baseline, vec![10, 20, 30, 40]);
    }
}
