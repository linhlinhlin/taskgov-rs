//! Pointer hover, click dispatch, and wheel scrolling handlers for [`GuiApp`]
//! (`#![forbid(unsafe_code)]`).

use taskgov_policy::ManualActionKind;
use taskgov_sys::open_file_location;

use super::grouping::group_key_id;
use super::i18n::strings;
use super::state::mark_onboarding_complete;
use super::theme::{GuiOverlay, GuiView, HitRect, HitTarget, ProcCategoryFilter, WelcomeStage};
use super::GuiApp;

impl GuiApp {
    pub(super) fn scroll_active_list(&mut self, delta: isize) {
        match self.active_view {
            GuiView::Processes => {
                let total = self.display_rows().len();
                let cap = if self.show_all_rows
                    || !self.search_query.is_empty()
                    || self.proc_category != ProcCategoryFilter::All
                {
                    total
                } else {
                    28.min(total)
                };
                let max_idx = cap.saturating_sub(1);
                self.proc_scroll =
                    (self.proc_scroll as isize + delta).clamp(0, max_idx as isize) as usize;
            }
            GuiView::Ports => {
                let max_idx = self.filtered_ports().len().saturating_sub(1);
                self.ports_scroll =
                    (self.ports_scroll as isize + delta).clamp(0, max_idx as isize) as usize;
            }
            GuiView::WaitChains | GuiView::Startup | GuiView::Services => {
                self.scroll_system_views(delta);
            }
            _ => {}
        }
    }

    pub(super) fn handle_hover(&mut self, x: i32, y: i32, hits: &[HitRect]) -> bool {
        let prev_cursor = self.cursor_pos;
        self.cursor_pos = Some((x, y));
        let next = hover_hit_target(hits, x, y);
        if next != self.hovered_target {
            self.hovered_target = next;
            if next.is_some() {
                self.motion.hover_blend.snap(0.25);
                self.motion.hover_blend.set_target(1.0);
            } else {
                self.motion.hover_blend.snap(0.0);
            }
            return true;
        }
        self.active_view == GuiView::Performance && prev_cursor != self.cursor_pos
    }

    pub(super) fn handle_click(&mut self, x: i32, y: i32, hits: &[HitRect]) -> bool {
        let Some(hit) = hits.iter().rev().find(|r| r.contains(x, y)) else {
            if self.search_focused {
                self.search_focused = false;
                return true;
            }
            return false;
        };
        if !matches!(
            hit.target,
            HitTarget::FocusSearch | HitTarget::ClearSearch | HitTarget::SidebarQuickSearch
        ) {
            self.search_focused = false;
        }
        match hit.target {
            HitTarget::SelectView(v) => self.select_view(v),
            HitTarget::ToggleSidebar => self.sidebar_collapsed = !self.sidebar_collapsed,
            HitTarget::SidebarQuickSearch => {
                self.open_command_palette();
            }
            HitTarget::ToggleMode => self.toggle_mode(),
            HitTarget::RestoreAll => self.restore_all(),
            HitTarget::ToggleTheme => self.toggle_theme(),
            HitTarget::ToggleLocale => self.toggle_locale(),
            HitTarget::TogglePause => {
                self.paused = !self.paused;
                if self.paused {
                    self.set_toast(strings(self.prefs.locale).toast_sampling_paused, true);
                } else {
                    self.toast.clear();
                    self.toast_expires_at = None;
                }
            }
            HitTarget::OpenWelcome => {
                self.overlay = GuiOverlay::Welcome(WelcomeStage::Intro);
                self.terminate_confirm = None;
                self.motion.welcome_slide.snap(0.0);
            }
            HitTarget::SortBy(sort) => {
                self.sort_by = sort;
                self.proc_scroll = 0;
            }
            HitTarget::SetProcViewMode(mode) => {
                self.proc_view_mode = mode;
                self.proc_scroll = 0;
            }
            HitTarget::SetProcCategory(cat) => {
                self.proc_category = cat;
                self.proc_scroll = 0;
            }
            HitTarget::FocusSearch => {
                self.search_focused = true;
            }
            HitTarget::ClearSearch => {
                self.search_query.clear();
                self.proc_scroll = 0;
            }
            HitTarget::ToggleAppGroup(key_id) => {
                if let Some(row) = self
                    .display_rows()
                    .into_iter()
                    .find(|r| r.is_group && group_key_id(&r.group_key) == key_id)
                {
                    if !self.expanded_groups.remove(&row.group_key) {
                        self.expanded_groups.insert(row.group_key);
                    }
                }
            }
            HitTarget::SelectProcessRow(id) => {
                if self.overlay.inspected_identity() == Some(id) {
                    self.overlay = GuiOverlay::None;
                    self.terminate_confirm = None;
                } else {
                    self.open_inspector_for_identity(id);
                }
            }
            HitTarget::InspectRow { pid, .. } => self.open_inspector_for_pid(pid),
            HitTarget::ManualAction(id, action) => {
                self.terminate_confirm = None;
                self.execute_manual_action(id, action);
            }
            HitTarget::OpenFileLocation(id) => {
                let t = strings(self.prefs.locale);
                let path = self
                    .snapshot
                    .processes
                    .iter()
                    .find(|p| p.identity == id)
                    .cloned()
                    .and_then(|p| self.meta_cache.resolve_path(&p));
                match path {
                    Some(p) => match open_file_location(&p) {
                        Ok(()) => self.set_toast(t.toast_opened_folder, true),
                        Err(e) => self.set_toast(e, false),
                    },
                    None => self.set_toast(t.toast_no_exe_path, false),
                }
            }
            HitTarget::ArmTerminate(id) => {
                self.terminate_confirm = Some(id);
            }
            HitTarget::CancelTerminate => {
                self.terminate_confirm = None;
            }
            HitTarget::ConfirmTerminate(id) => {
                self.terminate_confirm = None;
                self.execute_manual_action(id, ManualActionKind::Terminate);
            }
            HitTarget::ConfirmTerminateTree(id) => {
                self.terminate_confirm = None;
                self.execute_manual_action(id, ManualActionKind::TerminateTree);
            }
            HitTarget::CloseInspector => {
                self.overlay = GuiOverlay::None;
                self.terminate_confirm = None;
            }
            HitTarget::ToggleShowMore => self.show_all_rows = !self.show_all_rows,
            HitTarget::TogglePortsListen => {
                self.ports_listen_only = !self.ports_listen_only;
                self.ports_scroll = 0;
            }
            HitTarget::RefreshPorts => self.refresh_ports_now(),
            HitTarget::WelcomeNext => {
                self.overlay = GuiOverlay::Welcome(WelcomeStage::Setup);
                self.motion.welcome_slide.set_target(1.0);
            }
            HitTarget::WelcomeBack => {
                self.overlay = GuiOverlay::Welcome(WelcomeStage::Intro);
                self.motion.welcome_slide.set_target(0.0);
            }
            HitTarget::WelcomeToggleMode => self.toggle_mode(),
            HitTarget::WelcomeSkip | HitTarget::WelcomeFinish => {
                mark_onboarding_complete();
                self.overlay = GuiOverlay::None;
            }
            HitTarget::PaletteBackdrop => {
                self.close_command_palette();
            }
            HitTarget::PaletteSurface => {
                return false;
            }
            HitTarget::PaletteItem(idx) => {
                self.execute_palette_index(idx);
            }
            other => {
                let _ = self.handle_system_view_click(other);
            }
        }
        true
    }
}

/// Resolves the topmost interactive hover target at `(x, y)`, ignoring non-interactive modal
/// scrim/surface hitboxes so `IDC_HAND` only activates over clickable controls.
pub(super) fn hover_hit_target(hits: &[HitRect], x: i32, y: i32) -> Option<HitTarget> {
    hits.iter()
        .rev()
        .find(|r| r.contains(x, y))
        .map(|r| r.target)
        .filter(|t| !matches!(t, HitTarget::PaletteBackdrop | HitTarget::PaletteSurface))
}
