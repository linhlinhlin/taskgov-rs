//! Zero-lag Power-User Command Palette (`Ctrl+K`) for `wtm gui` (`#![forbid(unsafe_code)]`).
//!
//! Opens instantaneously (`0ms` — Emil Kowalski Power-User Gate) as an exclusive [`GuiOverlay`]
//! variant, providing bilingual fuzzy search across all 9 views, 6 system commands, and live
//! running processes directly to the Process Inspector.

use taskgov_core::ProcessIdentity;
use taskgov_sys::{DrawOp, FontTier, Rgb};

use super::charts::{push_text, push_text_centered};
use super::i18n::{strings, view_label, Locale};
use super::icons::draw_search_icon;
use super::palette::ThemeMode;
use super::theme::{GuiOverlay, GuiView, HitRect, HitTarget, WelcomeStage};
use super::GuiApp;
use crate::format::{fmt_mib, truncate_str};

#[derive(Debug, Clone, PartialEq)]
pub(super) enum PaletteAction {
    SwitchView(GuiView),
    ToggleMode,
    RestoreAll,
    TogglePause,
    ToggleTheme,
    ToggleLocale,
    OpenWelcome,
    InspectProcess(ProcessIdentity),
}

#[derive(Debug, Clone)]
pub(super) struct PaletteEntry {
    pub(super) title: String,
    pub(super) subtitle: String,
    pub(super) badge: String,
    pub(super) action: PaletteAction,
}

/// Case-insensitive tiered score: `4` prefix, `3` substring, `1` ordered subsequence, `0` miss.
pub(super) fn fuzzy_score(haystack: &str, needle: &str) -> u8 {
    let q = needle.trim().to_ascii_lowercase();
    if q.is_empty() {
        return 1;
    }
    let h = haystack.to_ascii_lowercase();
    if h.starts_with(&q) {
        return 4;
    }
    if h.contains(&q) {
        return 3;
    }
    let mut chars = q.chars().peekable();
    for ch in h.chars() {
        if chars.peek().copied() == Some(ch) {
            chars.next();
            if chars.peek().is_none() {
                return 1;
            }
        }
    }
    0
}

impl GuiApp {
    pub(super) fn open_command_palette(&mut self) {
        self.search_focused = false;
        self.terminate_confirm = None;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.overlay = GuiOverlay::CommandPalette;
    }

    pub(super) fn close_command_palette(&mut self) {
        if self.overlay.is_palette() {
            self.overlay = GuiOverlay::None;
            self.palette_query.clear();
            self.palette_selected = 0;
        }
    }

    pub(super) fn palette_entries(&self) -> Vec<PaletteEntry> {
        let loc = self.prefs.locale;
        let q = self.palette_query.trim();
        let (lbl_view, lbl_act, lbl_proc) = match loc {
            Locale::Vi => ("Trang", "Lệnh", "Chi tiết"),
            Locale::En => ("View", "Action", "Inspect"),
        };

        let mut scored_views: Vec<(u8, PaletteEntry)> = Vec::with_capacity(GuiView::ALL.len());
        for (idx, view) in GuiView::ALL.iter().copied().enumerate() {
            let title = view_label(view, loc).to_string();
            let key_hint = format!("{}", idx + 1);
            let hay = format!("{title} {view:?} {key_hint}");
            let sc = fuzzy_score(&title, q).max(fuzzy_score(&hay, q));
            if sc > 0 {
                scored_views.push((
                    sc,
                    PaletteEntry {
                        title,
                        subtitle: format!("{lbl_view} · #{key_hint}"),
                        badge: key_hint,
                        action: PaletteAction::SwitchView(view),
                    },
                ));
            }
        }
        if !q.is_empty() {
            scored_views.sort_by_key(|b| std::cmp::Reverse(b.0));
        }
        let mut out: Vec<PaletteEntry> = scored_views.into_iter().map(|(_, e)| e).collect();

        let cmds: [(&str, &str, &str, PaletteAction); 6] = match loc {
            Locale::Vi => [
                (
                    "Bật / Tắt chế độ Bảo vệ nền",
                    "protect observe enforce mode e",
                    "E",
                    PaletteAction::ToggleMode,
                ),
                (
                    "Khôi phục toàn bộ ưu tiên mặc định",
                    "restore default priorities reset x",
                    "X",
                    PaletteAction::RestoreAll,
                ),
                (
                    "Tạm dừng / Tiếp tục cập nhật trực tiếp",
                    "pause resume sampling space",
                    "Space",
                    PaletteAction::TogglePause,
                ),
                (
                    "Đổi giao diện Sáng / Tối",
                    "light dark theme color t",
                    "T",
                    PaletteAction::ToggleTheme,
                ),
                (
                    "Chuyển ngôn ngữ Tiếng Việt / English",
                    "language vi en locale l",
                    "L",
                    PaletteAction::ToggleLocale,
                ),
                (
                    "Mở hướng dẫn chào mừng TaskGov",
                    "welcome guide onboarding help",
                    "?",
                    PaletteAction::OpenWelcome,
                ),
            ],
            Locale::En => [
                (
                    "Toggle Background Protection Mode",
                    "protect observe enforce mode e",
                    "E",
                    PaletteAction::ToggleMode,
                ),
                (
                    "Restore All Default Priorities",
                    "restore default priorities reset x",
                    "X",
                    PaletteAction::RestoreAll,
                ),
                (
                    "Pause / Resume Live Sampling",
                    "pause resume sampling space",
                    "Space",
                    PaletteAction::TogglePause,
                ),
                (
                    "Switch Light / Dark Theme",
                    "light dark theme color t",
                    "T",
                    PaletteAction::ToggleTheme,
                ),
                (
                    "Switch Language (VI / EN)",
                    "language vi en locale l",
                    "L",
                    PaletteAction::ToggleLocale,
                ),
                (
                    "Open TaskGov Welcome Guide",
                    "welcome guide onboarding help",
                    "?",
                    PaletteAction::OpenWelcome,
                ),
            ],
        };
        let mut scored_cmds: Vec<(u8, PaletteEntry)> = Vec::with_capacity(cmds.len());
        for (title, kw, badge, action) in cmds {
            let sc = fuzzy_score(title, q).max(fuzzy_score(&format!("{title} {kw}"), q));
            if sc > 0 {
                scored_cmds.push((
                    sc,
                    PaletteEntry {
                        title: title.to_string(),
                        subtitle: lbl_act.to_string(),
                        badge: badge.to_string(),
                        action,
                    },
                ));
            }
        }
        if !q.is_empty() {
            scored_cmds.sort_by_key(|b| std::cmp::Reverse(b.0));
        }
        out.extend(scored_cmds.into_iter().map(|(_, e)| e));

        let mut scored_procs: Vec<(u8, &taskgov_core::ProcessSnapshot)> = self
            .snapshot
            .processes
            .iter()
            .filter(|p| p.identity.pid > 0)
            .filter_map(|p| {
                let hay = format!("{} pid {}", p.name, p.identity.pid);
                let sc = fuzzy_score(&p.name, q).max(fuzzy_score(&hay, q));
                (sc > 0).then_some((sc, p))
            })
            .collect();
        scored_procs.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cpu_percent.total_cmp(&a.1.cpu_percent))
                .then_with(|| b.1.working_set_bytes.cmp(&a.1.working_set_bytes))
        });
        let max_procs = if q.is_empty() { 5 } else { 10 };
        for (_, p) in scored_procs.into_iter().take(max_procs) {
            out.push(PaletteEntry {
                title: p.name.clone(),
                subtitle: format!(
                    "PID {} · {:.1}% CPU · {}",
                    p.identity.pid,
                    p.cpu_percent,
                    fmt_mib(p.working_set_bytes)
                ),
                badge: lbl_proc.to_string(),
                action: PaletteAction::InspectProcess(p.identity),
            });
        }
        out
    }

    pub(super) fn execute_palette_index(&mut self, idx: usize) {
        let entries = self.palette_entries();
        if entries.is_empty() {
            self.close_command_palette();
            return;
        }
        let Some(entry) = entries.get(idx.min(entries.len() - 1)) else {
            self.close_command_palette();
            return;
        };
        let action = entry.action.clone();
        self.close_command_palette();
        match action {
            PaletteAction::SwitchView(v) => self.select_view(v),
            PaletteAction::ToggleMode => self.toggle_mode(),
            PaletteAction::RestoreAll => self.restore_all(),
            PaletteAction::TogglePause => {
                self.paused = !self.paused;
                if self.paused {
                    self.set_toast(strings(self.prefs.locale).toast_sampling_paused, true);
                } else {
                    self.toast.clear();
                    self.toast_expires_at = None;
                }
            }
            PaletteAction::ToggleTheme => self.toggle_theme(),
            PaletteAction::ToggleLocale => self.toggle_locale(),
            PaletteAction::OpenWelcome => {
                self.overlay = GuiOverlay::Welcome(WelcomeStage::Intro);
                self.terminate_confirm = None;
                self.motion.welcome_slide.snap(0.0);
            }
            PaletteAction::InspectProcess(id) => {
                if self.active_view != GuiView::Processes {
                    self.select_view(GuiView::Processes);
                }
                self.open_inspector_for_identity(id);
            }
        }
    }

    pub(super) fn draw_command_palette(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        w: i32,
        h: i32,
    ) {
        let pal = self.palette();
        let entries = self.palette_entries();
        let selected = self.palette_selected.min(entries.len().saturating_sub(1));

        // Translucent backdrop scrim dimming the live workspace behind the Command Palette.
        let (scrim_rgb, scrim_alpha) = if self.prefs.theme == ThemeMode::Dark {
            (Rgb(0, 0, 0), 144)
        } else {
            (Rgb(15, 23, 42), 76)
        };
        ops.push(DrawOp::FillRectAlpha {
            x: 0,
            y: 0,
            w,
            h,
            color: scrim_rgb,
            alpha: scrim_alpha,
        });

        // Backdrop catch-all hit region (clicking outside modal dismisses palette cleanly).
        hits.push(HitRect {
            x: 0,
            y: 0,
            w,
            h,
            target: HitTarget::PaletteBackdrop,
        });

        let modal_w = 560.min(w - 64);
        let max_vis = 8usize;
        let row_h = 42;
        let list_h = if entries.is_empty() {
            52
        } else {
            (entries.len().min(max_vis) as i32) * row_h + 10
        };
        let modal_h = 50 + list_h + 34;
        let mx = (w - modal_w) / 2;
        let my = ((h as f32 * 0.13) as i32).clamp(48, (h - modal_h - 24).max(48));

        // Capture clicks inside the palette card surface so clicking the search bar or footer
        // never accidentally hits the backdrop and dismisses the modal.
        hits.push(HitRect {
            x: mx,
            y: my,
            w: modal_w,
            h: modal_h,
            target: HitTarget::PaletteSurface,
        });

        // Crisp elevated surface frame (subtle double-hairline halo for separation without 3D bevels).
        ops.push(DrawOp::RoundRect {
            x: mx - 2,
            y: my - 2,
            w: modal_w + 4,
            h: modal_h + 4,
            radius: 14,
            fill: Some(pal.bg_canvas),
            stroke: Some(pal.border_strong),
        });
        ops.push(DrawOp::RoundRect {
            x: mx,
            y: my,
            w: modal_w,
            h: modal_h,
            radius: 12,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_hair),
        });

        // Header search input row
        draw_search_icon(ops, mx + 16, my + 18, pal.ink_muted);
        let placeholder = match self.prefs.locale {
            Locale::Vi => "Tìm trang, lệnh hoặc tiến trình...",
            Locale::En => "Search views, commands, or processes...",
        };
        let input_txt = if self.palette_query.is_empty() {
            placeholder.to_string()
        } else {
            format!("{}|", self.palette_query)
        };
        push_text(
            ops,
            mx + 38,
            my + 13,
            modal_w - 94,
            24,
            &truncate_str(&input_txt, 56),
            if self.palette_query.is_empty() {
                pal.ink_muted
            } else {
                pal.ink_primary
            },
            false,
            false,
            FontTier::Body,
            false,
        );
        ops.push(DrawOp::RoundRect {
            x: mx + modal_w - 48,
            y: my + 14,
            w: 34,
            h: 22,
            radius: 5,
            fill: Some(pal.bg_elevated),
            stroke: Some(pal.border_subtle),
        });
        push_text_centered(
            ops,
            mx + modal_w - 48,
            my + 14,
            34,
            22,
            "Esc",
            pal.ink_muted,
            false,
            FontTier::Small,
        );
        ops.push(DrawOp::Line {
            x1: mx + 1,
            y1: my + 49,
            x2: mx + modal_w - 1,
            y2: my + 49,
            color: pal.border_subtle,
        });

        // Results list
        let list_y = my + 54;
        if entries.is_empty() {
            let empty_lbl = match self.prefs.locale {
                Locale::Vi => "Không tìm thấy trang, lệnh hay tiến trình phù hợp.",
                Locale::En => "No matching view, command, or process.",
            };
            push_text_centered(
                ops,
                mx + 16,
                list_y + 10,
                modal_w - 32,
                24,
                empty_lbl,
                pal.ink_muted,
                false,
                FontTier::Body,
            );
        } else {
            let start = if selected >= max_vis {
                selected + 1 - max_vis
            } else {
                0
            };
            for (vis_idx, entry) in entries.iter().skip(start).take(max_vis).enumerate() {
                let abs_idx = start + vis_idx;
                let ry = list_y + (vis_idx as i32) * row_h;
                let is_sel = abs_idx == selected;
                let is_hov = self.hovered_target == Some(HitTarget::PaletteItem(abs_idx));
                if is_sel || is_hov {
                    ops.push(DrawOp::RoundRect {
                        x: mx + 8,
                        y: ry,
                        w: modal_w - 16,
                        h: row_h - 4,
                        radius: 8,
                        fill: Some(if is_sel {
                            pal.bg_elevated
                        } else {
                            pal.bg_hover
                        }),
                        stroke: None,
                    });
                }
                push_text(
                    ops,
                    mx + 18,
                    ry + 4,
                    modal_w - 114,
                    18,
                    &truncate_str(&entry.title, 44),
                    if is_sel {
                        pal.ink_primary
                    } else {
                        pal.ink_secondary
                    },
                    is_sel,
                    false,
                    FontTier::Body,
                    false,
                );
                push_text(
                    ops,
                    mx + 18,
                    ry + 21,
                    modal_w - 114,
                    14,
                    &truncate_str(&entry.subtitle, 54),
                    pal.ink_muted,
                    false,
                    true,
                    FontTier::Small,
                    false,
                );
                let bw = (entry.badge.len() as i32 * 7 + 16).clamp(28, 72);
                ops.push(DrawOp::RoundRect {
                    x: mx + modal_w - 16 - bw,
                    y: ry + 9,
                    w: bw,
                    h: 20,
                    radius: 5,
                    fill: Some(pal.bg_canvas),
                    stroke: Some(pal.border_subtle),
                });
                push_text_centered(
                    ops,
                    mx + modal_w - 16 - bw,
                    ry + 9,
                    bw,
                    20,
                    &entry.badge,
                    pal.ink_muted,
                    false,
                    FontTier::Small,
                );
                hits.push(HitRect {
                    x: mx + 8,
                    y: ry,
                    w: modal_w - 16,
                    h: row_h - 4,
                    target: HitTarget::PaletteItem(abs_idx),
                });
            }
        }

        // Footer hints
        let fy = my + modal_h - 34;
        ops.push(DrawOp::Line {
            x1: mx + 1,
            y1: fy,
            x2: mx + modal_w - 1,
            y2: fy,
            color: pal.border_subtle,
        });
        let hint = match self.prefs.locale {
            Locale::Vi => "↑↓ Di chuyển · Enter Thực thi · Esc Đóng",
            Locale::En => "↑↓ Navigate · Enter Run · Esc Close",
        };
        push_text(
            ops,
            mx + 16,
            fy + 9,
            modal_w - 86,
            16,
            hint,
            pal.ink_muted,
            false,
            false,
            FontTier::Small,
            false,
        );
        push_text(
            ops,
            mx + modal_w - 64,
            fy + 9,
            48,
            16,
            &entries.len().to_string(),
            pal.ink_muted,
            false,
            true,
            FontTier::Small,
            true,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::fuzzy_score;

    #[test]
    fn fuzzy_matcher_handles_substring_subsequence_and_empty() {
        assert_eq!(fuzzy_score("Wait Chains", ""), 1);
        assert_eq!(fuzzy_score("wtm.exe", "wtm"), 4);
        assert_eq!(fuzzy_score("Wait Chains", "chain"), 3);
        assert_eq!(fuzzy_score("WmiPrvSE.exe", "wtm"), 0);
        assert_eq!(fuzzy_score("Wait Chains", "wch"), 1);
        assert!(fuzzy_score("wtm.exe", "wtm") > fuzzy_score("WMI Host (WmiPrvSE.exe)", "wtm"));
        assert_eq!(fuzzy_score("Wait Chains", "zzz"), 0);
    }
}
