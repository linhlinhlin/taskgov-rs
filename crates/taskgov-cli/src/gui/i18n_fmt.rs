//! Bilingual dynamic message formatters for `wtm gui` actions, outcomes, and view labels
//! (`#![forbid(unsafe_code)]`).

use taskgov_policy::{DecisionOutcome, GovernorAction, ManualActionKind, ManualActionResult};

use super::i18n::{strings, Locale};
use super::theme::GuiView;
use crate::format::fmt_mib;

pub const fn view_label(view: GuiView, locale: Locale) -> &'static str {
    let s = strings(locale);
    match view {
        GuiView::Processes => s.nav_processes,
        GuiView::Performance => s.nav_performance,
        GuiView::Analytics => s.nav_analytics,
        GuiView::WaitChains => s.nav_wait_chains,
        GuiView::Startup => s.nav_startup,
        GuiView::Services => s.nav_services,
        GuiView::Activity => s.nav_activity,
        GuiView::Ports => s.nav_ports,
        GuiView::Diagnostics => s.nav_diagnostics,
    }
}

pub fn outcome_label(outcome: &DecisionOutcome, locale: Locale) -> &'static str {
    let s = strings(locale);
    match outcome {
        DecisionOutcome::Applied => s.outcome_applied,
        DecisionOutcome::DryRunLogged => s.outcome_preview,
        DecisionOutcome::Failed(_) => s.outcome_failed,
        _ => s.outcome_skipped,
    }
}

pub fn plain_action(action: &GovernorAction, locale: Locale) -> String {
    match (locale, action) {
        (
            Locale::Vi,
            GovernorAction::RestrainProcess {
                priority,
                core_tier,
                ..
            },
        ) => match core_tier {
            Some(tier) => format!("Hạ ưu tiên xuống {priority:?} trên cụm lõi {tier:?}"),
            None => format!("Hạ ưu tiên xuống {priority:?}"),
        },
        (Locale::Vi, GovernorAction::RestoreProcess { .. }) => {
            "Khôi phục ưu tiên và cụm lõi ban đầu".into()
        }
        (
            Locale::Vi,
            GovernorAction::ApplyStaticRule {
                core_tier,
                priority,
                ..
            },
        ) => match (priority, core_tier) {
            (Some(p), Some(t)) => format!("Áp dụng quy tắc ({p:?}, lõi {t:?})"),
            (None, Some(t)) => format!("Ghim sang cụm lõi {t:?}"),
            (Some(p), None) => format!("Đặt ưu tiên {p:?}"),
            (None, None) => "Áp dụng quy tắc tùy chỉnh".into(),
        },
        (Locale::Vi, GovernorAction::TrimWorkingSet { rss_bytes, .. }) => {
            format!("Thu gọn bộ nhớ nhàn rỗi ({})", fmt_mib(*rss_bytes))
        }
        (
            Locale::Vi,
            GovernorAction::RefaultBackoff {
                next_cooldown_secs, ..
            },
        ) => format!("Tạm hoãn thu gọn RAM {next_cooldown_secs}s để tránh lỗi trang lặp"),
        (
            Locale::Vi,
            GovernorAction::ReportDeadlockCycle {
                foreground_pid,
                involved_pid,
            },
        ) => {
            format!("Phát hiện chu trình chờ khóa giữa PID {foreground_pid} và PID {involved_pid}")
        }
        (Locale::Vi, GovernorAction::SwitchPowerPlan { plan_name, .. }) => {
            format!("Chuyển gói năng lượng sang {plan_name}")
        }
        (Locale::Vi, GovernorAction::RestorePowerPlan { .. }) => {
            "Khôi phục gói năng lượng ban đầu".into()
        }
        (Locale::Vi, GovernorAction::TerminateProcess) => {
            "Kết thúc tiến trình theo yêu cầu người dùng".into()
        }
        (
            Locale::En,
            GovernorAction::RestrainProcess {
                priority,
                core_tier,
                ..
            },
        ) => match core_tier {
            Some(tier) => format!("Lowered priority to {priority:?} on {tier:?} cores"),
            None => format!("Lowered priority to {priority:?}"),
        },
        (Locale::En, GovernorAction::RestoreProcess { .. }) => {
            "Restored original priority and cores".into()
        }
        (
            Locale::En,
            GovernorAction::ApplyStaticRule {
                core_tier,
                priority,
                ..
            },
        ) => match (priority, core_tier) {
            (Some(p), Some(t)) => format!("Applied rule ({p:?}, {t:?} cores)"),
            (None, Some(t)) => format!("Placed on {t:?} cores"),
            (Some(p), None) => format!("Set priority to {p:?}"),
            (None, None) => "Applied custom policy rule".into(),
        },
        (Locale::En, GovernorAction::TrimWorkingSet { rss_bytes, .. }) => {
            format!("Trimmed idle memory ({})", fmt_mib(*rss_bytes))
        }
        (
            Locale::En,
            GovernorAction::RefaultBackoff {
                next_cooldown_secs, ..
            },
        ) => format!("Paused memory trim for {next_cooldown_secs}s to prevent refaults"),
        (
            Locale::En,
            GovernorAction::ReportDeadlockCycle {
                foreground_pid,
                involved_pid,
            },
        ) => format!("Detected wait cycle between PID {foreground_pid} and PID {involved_pid}"),
        (Locale::En, GovernorAction::SwitchPowerPlan { plan_name, .. }) => {
            format!("Switched power plan to {plan_name}")
        }
        (Locale::En, GovernorAction::RestorePowerPlan { .. }) => {
            "Restored original power plan".into()
        }
        (Locale::En, GovernorAction::TerminateProcess) => {
            "Ended process at operator request".into()
        }
    }
}

pub fn format_manual_action_toast(res: &ManualActionResult, locale: Locale) -> String {
    let t = strings(locale);
    if !res.ok {
        return match res.code.as_str() {
            "protected_system" | "protected_self" | "protected_realtime" => {
                t.toast_action_protected.to_string()
            }
            "access_denied" => t.toast_action_access_denied.to_string(),
            "not_found" => t.toast_action_not_found.to_string(),
            _ => res.detail.clone(),
        };
    }
    match (locale, res.action) {
        (Locale::Vi, ManualActionKind::Restrain) => format!(
            "Đã hạ ưu tiên & bật EcoQoS cho {} (PID {})",
            res.process_name, res.pid
        ),
        (Locale::En, ManualActionKind::Restrain) => format!(
            "Lowered priority + EcoQoS on {} (PID {})",
            res.process_name, res.pid
        ),
        (Locale::Vi, ManualActionKind::Restore) => format!(
            "Đã khôi phục ưu tiên ban đầu cho {} (PID {})",
            res.process_name, res.pid
        ),
        (Locale::En, ManualActionKind::Restore) => format!(
            "Restored original priority on {} (PID {})",
            res.process_name, res.pid
        ),
        (Locale::Vi, ManualActionKind::Trim) => {
            let reclaimed = match (res.rss_before_bytes, res.rss_after_bytes) {
                (Some(b), Some(a)) => fmt_mib(b.saturating_sub(a)),
                _ => "0 B".into(),
            };
            let after = res.rss_after_bytes.map(fmt_mib).unwrap_or_default();
            format!(
                "Đã thu gọn {} (PID {}): giải phóng {} -> {}",
                res.process_name, res.pid, reclaimed, after
            )
        }
        (Locale::En, ManualActionKind::Trim) => {
            let reclaimed = match (res.rss_before_bytes, res.rss_after_bytes) {
                (Some(b), Some(a)) => fmt_mib(b.saturating_sub(a)),
                _ => "0 B".into(),
            };
            let after = res.rss_after_bytes.map(fmt_mib).unwrap_or_default();
            format!(
                "Trimmed {} (PID {}): reclaimed {} -> {}",
                res.process_name, res.pid, reclaimed, after
            )
        }
        (Locale::Vi, ManualActionKind::Terminate) => {
            format!("Đã kết thúc tác vụ {} (PID {})", res.process_name, res.pid)
        }
        (Locale::En, ManualActionKind::Terminate) => {
            format!("Ended task {} (PID {})", res.process_name, res.pid)
        }
        (Locale::Vi, ManualActionKind::TerminateTree) => {
            format!(
                "Đã kết thúc cây tiến trình {} (PID {})",
                res.process_name, res.pid
            )
        }
        (Locale::En, ManualActionKind::TerminateTree) => {
            format!("Ended process tree {} (PID {})", res.process_name, res.pid)
        }
        (Locale::Vi, ManualActionKind::CreateDump) => {
            format!("Đã xuất tệp dump {}: {}", res.process_name, res.detail)
        }
        (Locale::En, ManualActionKind::CreateDump) => {
            format!(
                "Created memory dump for {}: {}",
                res.process_name, res.detail
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilingual_dictionaries_are_complete_and_distinct() {
        for loc in [Locale::Vi, Locale::En] {
            let s = strings(loc);
            let fields = [
                s.nav_processes,
                s.nav_performance,
                s.nav_analytics,
                s.nav_wait_chains,
                s.nav_startup,
                s.nav_services,
                s.nav_activity,
                s.nav_ports,
                s.nav_diagnostics,
                s.act_end_tree,
                s.act_dump,
                s.act_wait_chain,
                s.st_running,
                s.st_sync_wait,
                s.startup_enabled,
                s.svc_running,
                s.act_restrain,
                s.act_restore,
                s.act_trim,
                s.search_placeholder,
                s.ports_listen_only,
                s.sidebar_svc_short,
                s.sidebar_offline_short,
                s.conn_disconnected,
                s.sidebar_local_short,
                s.nav_section_monitor,
                s.nav_section_system,
                s.sidebar_search,
                s.sidebar_pulse_title,
                s.welcome_guide,
                s.enable_protection,
                s.pause_protection,
                s.restore_defaults,
                s.welcome_title_1,
                s.welcome_title_2,
                s.open_taskgov,
            ];
            for f in fields {
                assert!(!f.trim().is_empty(), "empty i18n field for {loc:?}");
            }
            for v in GuiView::ALL {
                assert!(!view_label(v, loc).is_empty());
            }
        }
        assert_ne!(
            strings(Locale::Vi).nav_processes,
            strings(Locale::En).nav_processes
        );
        assert_ne!(
            strings(Locale::Vi).enable_protection,
            strings(Locale::En).enable_protection
        );
    }
}
