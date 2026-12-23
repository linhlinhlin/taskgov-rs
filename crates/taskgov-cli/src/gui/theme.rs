//! Restraint-first matte-obsidian desktop palette, view enums, and hit-test regions for `wtm gui`.
//!
//! Designed around quiet surfaces, minimal borders, sentence-case clarity, one filled primary
//! action per view, and color reserved strictly for exceptions and active protection.

use taskgov_sys::Rgb;

pub(super) const BG_CANVAS: Rgb = Rgb(14, 14, 17);
pub(super) const BG_SIDEBAR: Rgb = Rgb(18, 18, 22);
pub(super) const BG_SURFACE: Rgb = Rgb(22, 22, 27);
pub(super) const BG_ELEVATED: Rgb = Rgb(29, 29, 36);
pub(super) const BORDER_HAIR: Rgb = Rgb(37, 37, 45);
pub(super) const BORDER_STRONG: Rgb = Rgb(58, 58, 70);

pub(super) const INK_PRIMARY: Rgb = Rgb(242, 242, 245);
pub(super) const INK_SECONDARY: Rgb = Rgb(168, 168, 179);
pub(super) const INK_MUTED: Rgb = Rgb(118, 118, 130);

pub(super) const PRIMARY_BG: Rgb = Rgb(242, 242, 245);
pub(super) const PRIMARY_INK: Rgb = Rgb(14, 14, 17);

pub(super) const SIGNAL_RED: Rgb = Rgb(229, 72, 55);
pub(super) const SIGNAL_RED_BG: Rgb = Rgb(52, 23, 21);
pub(super) const SIGNAL_RED_INK: Rgb = Rgb(255, 255, 255);
pub(super) const SIGNAL_OK: Rgb = Rgb(76, 175, 116);
pub(super) const SIGNAL_OK_BG: Rgb = Rgb(20, 42, 30);

/// Primary desktop navigation section shown in `wtm gui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuiView {
    Processes,
    Performance,
    Activity,
    Diagnostics,
}

impl GuiView {
    pub(super) const ALL: [Self; 4] = [
        Self::Processes,
        Self::Performance,
        Self::Activity,
        Self::Diagnostics,
    ];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Processes => "Processes",
            Self::Performance => "Performance",
            Self::Activity => "Activity",
            Self::Diagnostics => "Diagnostics",
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HitTarget {
    SelectView(GuiView),
    ToggleMode,
    RestoreAll,
    TogglePause,
    OpenWelcome,
    SortBy(GuiSort),
    SelectProcessRow(usize),
    CloseInspector,
    ToggleShowMore,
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
