//! Shared formatting and display helpers for CLI, TUI, and Service output.

use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use taskgov_core::ProcessTreeNode;
use taskgov_policy::{DecisionOutcome, GovernorAction, GovernorDecision, RuleSource};

pub fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn fmt_mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
}

pub fn fmt_rate(bps: u64) -> String {
    if bps >= 1024 * 1024 {
        format!("{:.1} MiB/s", bps as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} KiB/s", bps as f64 / 1024.0)
    }
}

pub fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('~');
        out
    }
}

pub fn parse_hex_or_dec(raw: &str) -> Result<usize, Box<dyn std::error::Error>> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Ok(usize::from_str_radix(hex, 16)?)
    } else {
        Ok(s.parse::<usize>()?)
    }
}

pub fn outcome_tag(outcome: &DecisionOutcome) -> &'static str {
    match outcome {
        DecisionOutcome::DryRunLogged => "DRY-RUN",
        DecisionOutcome::Applied => "APPLIED",
        DecisionOutcome::DiagnosticOnly => "DIAG   ",
        DecisionOutcome::AccessDeniedBackoff => "DENIED ",
        DecisionOutcome::IdentityMismatchSkipped => "PID-CHG",
        DecisionOutcome::Planned => "PLANNED",
        DecisionOutcome::Failed(_) => "FAILED ",
    }
}

pub fn source_label(source: &RuleSource) -> String {
    match source {
        RuleSource::ProBalance => "ProBalance".to_string(),
        RuleSource::WctPriorityInheritance => "uPIP-WCT".to_string(),
        RuleSource::WctDeadlockDetector => "Deadlock".to_string(),
        RuleSource::StaticRule(name) => format!("Rule:{name}"),
        RuleSource::MemoryGuard => "SmartTrim".to_string(),
        RuleSource::PowerProfile(name) => format!("Power:{name}"),
        RuleSource::ManualUser => "Manual".to_string(),
        RuleSource::ShutdownRestore => "Shutdown".to_string(),
    }
}

pub fn compact_action(action: &GovernorAction) -> String {
    match action {
        GovernorAction::RestrainProcess {
            level,
            priority,
            core_tier,
            eco_qos,
            memory_priority,
            io_priority,
        } => format!(
            "Restrain({level:?}, {priority:?}, {core_tier:?}, {eco_qos:?}, mem={memory_priority:?}, io={io_priority:?})"
        ),
        GovernorAction::RestoreProcess {
            priority,
            restore_cpu_sets,
            restore_affinity_mask,
            restore_power_throttling,
            restore_memory_priority,
            restore_io_priority,
            restore_mask,
        } => format!(
            "Restore({priority:?}, sets={}, aff={restore_affinity_mask:?}, pt={restore_power_throttling:?}, mem={restore_memory_priority:?}, io={restore_io_priority:?}, mask=p{}/c{}/pt{}/m{}/io{})",
            restore_cpu_sets.as_ref().map(|v| v.len()).unwrap_or(0),
            u8::from(restore_mask.priority),
            u8::from(restore_mask.cores),
            u8::from(restore_mask.power_throttling),
            u8::from(restore_mask.memory_priority),
            u8::from(restore_mask.io_priority),
        ),
        GovernorAction::ApplyStaticRule {
            priority,
            core_tier,
            affinity_mask,
            eco_qos,
        } => format!(
            "Rule(prio={priority:?}, cores={core_tier:?}, aff={affinity_mask:?}, eco={eco_qos:?})"
        ),
        GovernorAction::TrimWorkingSet {
            rss_bytes,
            system_memory_load_percent,
        } => format!("SmartTrim({}, ram={system_memory_load_percent}%)", fmt_mib(*rss_bytes)),
        GovernorAction::RefaultBackoff {
            page_fault_rate_per_sec,
            next_cooldown_secs,
        } => format!("RefaultBackoff({page_fault_rate_per_sec:.0} PF/s -> cd={next_cooldown_secs}s)"),
        GovernorAction::ReportDeadlockCycle {
            foreground_pid,
            involved_pid,
        } => format!("DeadlockCycle(fg={foreground_pid}, pid={involved_pid})"),
        GovernorAction::SwitchPowerPlan { plan_name, .. } => format!("Power({plan_name})"),
        GovernorAction::RestorePowerPlan { target_guid } => format!("RestorePower({target_guid})"),
        GovernorAction::TerminateProcess => "TerminateProcess".into(),
    }
}

/// Writes one line to stdout without panicking on `ErrorKind::BrokenPipe` (`B7`).
/// Returns `Ok(false)` if downstream closed the pipe so long-running governors exit cleanly
/// and restore OS state instead of aborting.
pub fn write_stdout_line(line: &str) -> io::Result<bool> {
    let mut out = io::stdout().lock();
    match writeln!(out, "{line}") {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn write_governor_decision(d: &GovernorDecision) -> io::Result<bool> {
    let tag = outcome_tag(&d.outcome);
    let source = source_label(&d.source);
    let action_desc = compact_action(&d.action);
    let pid_str = d
        .pid
        .map(|p| format!("PID {p}"))
        .unwrap_or_else(|| "SYSTEM".to_string());
    if !write_stdout_line(&format!(
        "  [{tag}] ({source}) {} ({pid_str}) -> {action_desc} | {}",
        d.process_name, d.reason
    ))? {
        return Ok(false);
    }
    if let DecisionOutcome::Failed(err) = &d.outcome {
        if !write_stdout_line(&format!("           error: {err}"))? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn print_tree_node(node: &ProcessTreeNode, prefix: &str, is_last: bool, depth: usize) {
    let branch = if depth == 0 {
        ""
    } else if is_last {
        "`-- "
    } else {
        "|-- "
    };
    let fg = if node.is_foreground {
        " [FG]"
    } else if node.subtree_has_foreground {
        " [FG-TREE]"
    } else {
        ""
    };
    let sub = if node.subtree_process_count > 1 {
        format!(
            "  [Sub:{}p CPU {:5.1}% RSS {}]",
            node.subtree_process_count,
            node.subtree_cpu_percent,
            fmt_mib(node.subtree_working_set_bytes)
        )
    } else {
        String::new()
    };
    println!(
        "{prefix}{branch}{} (PID {})  CPU {:5.1}%  RSS {:>10}  H:{:<5} T:{}{}{}",
        node.name,
        node.pid,
        node.cpu_percent,
        fmt_mib(node.working_set_bytes),
        node.handle_count,
        node.thread_count,
        sub,
        fg
    );

    let next_prefix = if depth == 0 {
        String::new()
    } else if is_last {
        format!("{prefix}    ")
    } else {
        format!("{prefix}|   ")
    };

    let len = node.children.len();
    for (idx, child) in node.children.iter().enumerate() {
        print_tree_node(child, &next_prefix, idx + 1 == len, depth + 1);
    }
}
