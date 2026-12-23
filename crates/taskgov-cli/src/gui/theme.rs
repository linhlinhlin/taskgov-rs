//! View enums, typed modal overlay state machine, and hit-test regions for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Enforces `deterministic-codebase` Layer 1 ("Make illegal states unrepresentable") by folding
//! Welcome onboarding and Process Inspector into a single [`GuiOverlay`] union so overlapping
//! modals are impossible at compile time.

use taskgov_core::ProcessIdentity;
use taskgov_policy::ManualActionKind;

/// Primary desktop navigation section shown in `wtm gui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuiView {
    Processes,
    Performance,
    Analytics,
    WaitChains,
    Startup,
    Services,
    Activity,
    Ports,
    Diagnostics,
}

impl GuiView {
    pub(super) const ALL: [Self; 9] = [
        Self::Processes,
        Self::Performance,
        Self::Analytics,
        Self::WaitChains,
        Self::Startup,
        Self::Services,
        Self::Activity,
        Self::Ports,
        Self::Diagnostics,
    ];

    /// Exact vertical pixel origin of the 26 px sidebar navigation pill for spring target tracking.
    /// Fits cleanly inside `620 px` min height with `20 px` breathing room above the Governor Pulse card.
    #[inline]
    pub(super) const fn nav_pill_y(self) -> f64 {
        match self {
            Self::Processes => 112.0,
            Self::Performance => 142.0,
            Self::Analytics => 172.0,
            Self::WaitChains => 226.0,
            Self::Startup => 254.0,
            Self::Services => 282.0,
            Self::Activity => 310.0,
            Self::Ports => 338.0,
            Self::Diagnostics => 366.0,
        }
    }
}

/// Filter pills for the Windows Services view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ServicesFilter {
    All,
    Running,
    Stopped,
}

/// Action button target for a single Windows Service row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ServiceBtnKind {
    Start,
    Stop,
    Restart,
}

/// Process table organization mode (Task Manager parity: Grouped by default, Flat, or Tree).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProcViewMode {
    Grouped,
    Flat,
    Tree,
}

/// Quick application category filter chips above the process list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProcCategoryFilter {
    All,
    Apps,
    Background,
    HighLoad,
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

/// Exclusive overlay state: Welcome onboarding, Process Inspector, and Command Palette can NEVER coexist.
/// Anchors Inspector to exact [`ProcessIdentity`] `(pid, creation_time_100ns)` to block PID-reuse races.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GuiOverlay {
    None,
    Welcome(WelcomeStage),
    Inspector(ProcessIdentity),
    CommandPalette,
}

impl GuiOverlay {
    #[inline]
    pub(super) const fn is_welcome(self) -> bool {
        matches!(self, Self::Welcome(_))
    }

    #[inline]
    pub(super) const fn is_palette(self) -> bool {
        matches!(self, Self::CommandPalette)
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
    pub(super) const fn inspected_identity(self) -> Option<ProcessIdentity> {
        match self {
            Self::Inspector(id) => Some(id),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HitTarget {
    SelectView(GuiView),
    ToggleSidebar,
    SidebarQuickSearch,
    ToggleMode,
    RestoreAll,
    TogglePause,
    ToggleTheme,
    ToggleLocale,
    OpenWelcome,
    SortBy(GuiSort),
    SetProcViewMode(ProcViewMode),
    SetProcCategory(ProcCategoryFilter),
    FocusSearch,
    ClearSearch,
    SelectProcessRow(ProcessIdentity),
    ToggleAppGroup(u64),
    InspectRow { row: usize, pid: u32 },
    ManualAction(ProcessIdentity, ManualActionKind),
    OpenFileLocation(ProcessIdentity),
    OpenWaitChainsFor(ProcessIdentity),
    SelectWaitProcess(ProcessIdentity),
    RefreshWaitDetail,
    SetAffinityPreset(ProcessIdentity, u64),
    ToggleStartupItem(usize),
    RefreshStartup,
    SetServicesFilter(ServicesFilter),
    RefreshServices,
    ControlServiceRow(usize, ServiceBtnKind),
    ArmTerminate(ProcessIdentity),
    ConfirmTerminate(ProcessIdentity),
    ConfirmTerminateTree(ProcessIdentity),
    CancelTerminate,
    CloseInspector,
    ToggleShowMore,
    TogglePortsListen,
    RefreshPorts,
    WelcomeNext,
    WelcomeBack,
    WelcomeSkip,
    WelcomeFinish,
    WelcomeToggleMode,
    PaletteBackdrop,
    PaletteSurface,
    PaletteItem(usize),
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
        assert_eq!(ov.inspected_identity(), None);

        let id = ProcessIdentity {
            pid: 4242,
            creation_time_100ns: 123_456,
        };
        ov = GuiOverlay::Inspector(id);
        assert!(!ov.is_welcome());
        assert_eq!(ov.welcome_stage(), None);
        assert_eq!(ov.inspected_identity(), Some(id));

        ov = GuiOverlay::CommandPalette;
        assert!(ov.is_palette());
        assert!(!ov.is_welcome());
        assert_eq!(ov.inspected_identity(), None);

        ov = GuiOverlay::None;
        assert!(!ov.is_welcome());
        assert!(!ov.is_palette());
        assert_eq!(ov.inspected_identity(), None);
    }
}
