//! View enums, typed modal overlay state machine, and hit-test regions for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Enforces `deterministic-codebase` Layer 1 ("Make illegal states unrepresentable") by folding
//! Welcome onboarding and Process Inspector into a single [`GuiOverlay`] union so overlapping
//! modals are impossible at compile time.

use taskgov_policy::ManualActionKind;

/// Primary desktop navigation section shown in `wtm gui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuiView {
    Processes,
    Performance,
    Activity,
    Ports,
    Diagnostics,
}

impl GuiView {
    pub(super) const ALL: [Self; 5] = [
        Self::Processes,
        Self::Performance,
        Self::Activity,
        Self::Ports,
        Self::Diagnostics,
    ];

    #[inline]
    pub(super) const fn index(self) -> usize {
        match self {
            Self::Processes => 0,
            Self::Performance => 1,
            Self::Activity => 2,
            Self::Ports => 3,
            Self::Diagnostics => 4,
        }
    }

    /// Exact vertical pixel origin of the sidebar navigation pill for spring target tracking.
    #[inline]
    pub(super) const fn nav_pill_y(self) -> f64 {
        76.0 + (self.index() as f64) * 40.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GuiSort {
    Cpu,
    Memory,
    DiskIo,
    Pid,
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WelcomeStage {
    Intro,
    Setup,
}

/// Exclusive overlay state: Welcome onboarding and Process Inspector can NEVER coexist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GuiOverlay {
    None,
    Welcome(WelcomeStage),
    Inspector(u32),
}

impl GuiOverlay {
    #[inline]
    pub(super) const fn is_welcome(self) -> bool {
        matches!(self, Self::Welcome(_))
    }

    #[cfg(test)]
    #[inline]
    pub(super) const fn welcome_stage(self) -> Option<WelcomeStage> {
        match self {
            Self::Welcome(stage) => Some(stage),
            _ => None,
        }
    }

    #[inline]
    pub(super) const fn inspected_pid(self) -> Option<u32> {
        match self {
            Self::Inspector(pid) => Some(pid),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HitTarget {
    SelectView(GuiView),
    ToggleMode,
    RestoreAll,
    TogglePause,
    ToggleTheme,
    ToggleLocale,
    OpenWelcome,
    SortBy(GuiSort),
    FocusSearch,
    ClearSearch,
    SelectProcessRow(usize),
    InspectRow { row: usize, pid: u32 },
    ManualAction(u32, ManualActionKind),
    CloseInspector,
    ToggleShowMore,
    TogglePortsListen,
    RefreshPorts,
    WelcomeNext,
    WelcomeBack,
    WelcomeSkip,
    WelcomeFinish,
    WelcomeToggleMode,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct HitRect {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) w: i32,
    pub(super) h: i32,
    pub(super) target: HitTarget,
}

impl HitRect {
    #[inline]
    pub(super) fn contains(self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_union_prevents_overlapping_welcome_and_inspector() {
        let mut ov = GuiOverlay::Welcome(WelcomeStage::Intro);
        assert!(ov.is_welcome());
        assert_eq!(ov.inspected_pid(), None);

        ov = GuiOverlay::Inspector(4242);
        assert!(!ov.is_welcome());
        assert_eq!(ov.welcome_stage(), None);
        assert_eq!(ov.inspected_pid(), Some(4242));

        ov = GuiOverlay::None;
        assert!(!ov.is_welcome());
        assert_eq!(ov.inspected_pid(), None);
    }
}
