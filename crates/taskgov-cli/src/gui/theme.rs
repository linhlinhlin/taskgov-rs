//! Matte-obsidian + single-vermilion design tokens and interactive hit-test regions for `wtm gui`.
//!
//! Follows a restrained monochrome hardware-console aesthetic inspired by dot-matrix instrumentation:
//! quiet near-black canvas, matte rounded Bento cards with subtle `1px` hairlines, crisp off-white
//! typography, and ONE focal vermilion accent reserved strictly for live signals, peaks, over-budget
//! alerts, foreground focus, and active enforcement.

use taskgov_sys::Rgb;

pub(super) const BG_CANVAS: Rgb = Rgb(11, 11, 13);
pub(super) const BG_CARD: Rgb = Rgb(20, 20, 23);
pub(super) const BG_INSET: Rgb = Rgb(27, 27, 32);
pub(super) const BG_ROW_SELECTED: Rgb = Rgb(32, 32, 38);
pub(super) const BORDER_HAIR: Rgb = Rgb(39, 39, 46);
pub(super) const BORDER_STRONG: Rgb = Rgb(66, 66, 76);

pub(super) const DOT_OFF: Rgb = Rgb(38, 38, 45);
pub(super) const DOT_DIM: Rgb = Rgb(92, 92, 104);
pub(super) const DOT_MID: Rgb = Rgb(154, 154, 166);
pub(super) const DOT_ON: Rgb = Rgb(236, 236, 241);

pub(super) const INK_PRIMARY: Rgb = Rgb(242, 242, 245);
pub(super) const INK_SECONDARY: Rgb = Rgb(178, 178, 188);
pub(super) const INK_MUTED: Rgb = Rgb(124, 124, 136);
pub(super) const INK_ON_ACCENT: Rgb = Rgb(255, 255, 255);

pub(super) const SIGNAL_RED: Rgb = Rgb(240, 68, 56);
pub(super) const SIGNAL_RED_SOFT: Rgb = Rgb(96, 30, 27);
pub(super) const SIGNAL_RED_PEAK: Rgb = Rgb(255, 96, 82);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GuiSort {
    Cpu,
    Memory,
    Handles,
    Pid,
}

impl GuiSort {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Memory => "RSS",
            Self::Handles => "HND",
            Self::Pid => "PID",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HitTarget {
    ToggleMode,
    RestoreAll,
    TogglePause,
    SortBy(GuiSort),
    SelectProcessRow(usize),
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
