//! Keyboard input handling, selection navigation, and Zero-TOCTOU manual process actions for `wtm tui`.

use crossterm::event::{KeyCode, KeyModifiers};
use taskgov_policy::DecisionOutcome;
use taskgov_sys::{
    apply_verified_controls, trim_verified_working_set, EcoQosState, PriorityClass,
    ProcessControlPatch,
};

use super::{ActiveTab, TuiApp, TuiBackend, TuiSort};
use crate::format::unix_now_ms;
use crate::service_ipc::{request_restore_all, request_set_dry_run};

impl TuiApp {
    pub(super) fn apply_manual_action(&mut self, action: char) {
        let Some(p) = self.selected_process() else {
            self.status_toast = "No process selected".into();
            return;
        };
        let pid = p.identity.pid;
        let ct = p.identity.creation_time_100ns;
        let name = p.name;

        if self.is_denylisted(&name) {
            self.status_toast = format!("REFUSED: `{name}` (PID {pid}) is in Safe Denylist");
            return;
        }

        let res = match action {
            'b' => apply_verified_controls(
                pid,
                ct,
                &ProcessControlPatch {
                    priority: Some(PriorityClass::BelowNormal),
                    ..Default::default()
                },
            )
            .map(|_| format!("PID {pid} ({name}): Priority -> BelowNormal")),
            'n' => apply_verified_controls(
                pid,
                ct,
                &ProcessControlPatch {
                    priority: Some(PriorityClass::Normal),
                    ..Default::default()
                },
            )
            .map(|_| format!("PID {pid} ({name}): Priority -> Normal")),
            'k' => {
                let pool = self.background_pool_ids().to_vec();
                if pool.is_empty() {
                    self.status_toast =
                        "No background CPU pool available on single-core host".into();
                    return;
                }
                apply_verified_controls(
                    pid,
                    ct,
                    &ProcessControlPatch {
                        cpu_sets: Some(&pool),
                        ..Default::default()
                    },
                )
                .map(|_| {
                    format!(
                        "PID {pid} ({name}): Placed onto BackgroundPool ({} logical cores)",
                        pool.len()
                    )
                })
            }
            'a' => apply_verified_controls(
                pid,
                ct,
                &ProcessControlPatch {
                    cpu_sets: Some(&[]),
                    ..Default::default()
                },
            )
            .map(|_| format!("PID {pid} ({name}): CPU Sets cleared (All cores)")),
            'o' => apply_verified_controls(
                pid,
                ct,
                &ProcessControlPatch {
                    eco_qos: Some(EcoQosState::Enabled),
                    ..Default::default()
                },
            )
            .map(|_| format!("PID {pid} ({name}): EcoQoS (Efficiency Mode) -> Enabled")),
            't' => trim_verified_working_set(pid, ct)
                .map(|_| format!("PID {pid} ({name}): Working set trimmed (Zero-TOCTOU)")),
            _ => return,
        };

        self.status_toast = match res {
            Ok(msg) => msg,
            Err(err) => format!("PID {pid} ({name}) failed: {err}"),
        };
    }

    pub(super) fn toggle_dry_run(&mut self) {
        let next_dry = !self.is_dry_run();
        match &mut self.backend {
            TuiBackend::ServiceClient {
                pipe,
                dry_run,
                config,
                ..
            } => match request_set_dry_run(pipe, next_dry) {
                Ok(()) => {
                    *dry_run = next_dry;
                    config.dry_run = next_dry;
                    self.status_toast = if next_dry {
                        "Service Governor switched to safe DRY-RUN mode".into()
                    } else {
                        "Service Governor switched to ACTIVE ENFORCE mode".into()
                    };
                }
                Err(err) => {
                    self.status_toast = format!("Service set_dry_run failed: {err}");
                }
            },
            TuiBackend::Standalone { runtime, .. } => {
                runtime.set_dry_run(next_dry);
                self.status_toast = if next_dry {
                    "Governor switched to safe DRY-RUN mode".into()
                } else {
                    "Governor switched to ACTIVE ENFORCE mode".into()
                };
            }
        }
    }

    pub(super) fn trigger_restore_all(&mut self) {
        match &mut self.backend {
            TuiBackend::ServiceClient { pipe, .. } => match request_restore_all(pipe) {
                Ok(()) => {
                    self.status_toast = "Requested RestoreAll on running 24/7 Service".into();
                }
                Err(err) => {
                    self.status_toast = format!("Service RestoreAll failed: {err}");
                }
            },
            TuiBackend::Standalone { runtime, .. } => {
                let restored = runtime.restore_all(unix_now_ms());
                let applied = restored
                    .iter()
                    .filter(|d| d.outcome == DecisionOutcome::Applied)
                    .count();
                self.active_restraints = runtime.active_restraint_count();
                self.enforced_restraints = runtime.enforced_restraint_count();
                self.status_toast = format!(
                    "RestoreAll: {applied}/{} adjustment(s) applied cleanly ({} remaining)",
                    restored.len(),
                    self.enforced_restraints
                );
            }
        }
    }

    pub(super) fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> bool {
        if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            return true;
        }
        if self.inspect_modal.is_some() {
            if matches!(code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) {
                self.inspect_modal = None;
            }
            return false;
        }
        if self.filter_mode {
            match code {
                KeyCode::Esc => {
                    self.filter_mode = false;
                    self.filter_query.clear();
                    self.selected_identity = None;
                    self.proc_table_state.select(Some(0));
                    self.reconcile_selection_after_refresh();
                }
                KeyCode::Enter => {
                    self.filter_mode = false;
                    self.reconcile_selection_after_refresh();
                }
                KeyCode::Backspace => {
                    self.filter_query.pop();
                    self.selected_identity = None;
                    self.proc_table_state.select(Some(0));
                    self.reconcile_selection_after_refresh();
                }
                KeyCode::Char(c) => {
                    self.filter_query.push(c);
                    self.selected_identity = None;
                    self.proc_table_state.select(Some(0));
                    self.reconcile_selection_after_refresh();
                }
                _ => {}
            }
            return false;
        }

        match code {
            KeyCode::Char('q') => return true,
            KeyCode::Tab => {
                self.active_tab = self.active_tab.next();
                if self.active_tab == ActiveTab::Ports {
                    self.refresh_ports();
                }
            }
            KeyCode::BackTab => {
                self.active_tab = self.active_tab.prev();
                if self.active_tab == ActiveTab::Ports {
                    self.refresh_ports();
                }
            }
            KeyCode::Char('1') => self.active_tab = ActiveTab::Processes,
            KeyCode::Char('2') => self.active_tab = ActiveTab::TreeGroups,
            KeyCode::Char('3') => {
                self.active_tab = ActiveTab::Ports;
                self.refresh_ports();
            }
            KeyCode::Char('4') => self.active_tab = ActiveTab::Governor,
            KeyCode::Char('e') => self.toggle_dry_run(),
            KeyCode::Char('x') => self.trigger_restore_all(),
            KeyCode::Char('r') => {
                self.refresh_tick();
                self.status_toast = "Manual telemetry refresh complete".into();
            }
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') if self.active_tab != ActiveTab::Processes => {
                self.move_selection(-1);
            }
            KeyCode::Up => self.move_selection(-1),
            KeyCode::PageDown => self.move_selection(10),
            KeyCode::PageUp => self.move_selection(-10),
            KeyCode::Char('/') if self.active_tab == ActiveTab::Processes => {
                self.filter_mode = true;
            }
            KeyCode::Char('c') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Cpu;
                self.reconcile_selection_after_refresh();
                self.status_toast = "Sorted processes by CPU%".into();
            }
            KeyCode::Char('m') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Mem;
                self.reconcile_selection_after_refresh();
                self.status_toast = "Sorted processes by Memory (RSS)".into();
            }
            KeyCode::Char('h') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Handles;
                self.reconcile_selection_after_refresh();
                self.status_toast = "Sorted processes by Handle count".into();
            }
            KeyCode::Char('p') if self.active_tab == ActiveTab::Processes => {
                self.sort_by = TuiSort::Pid;
                self.reconcile_selection_after_refresh();
                self.status_toast = "Sorted processes by PID".into();
            }
            KeyCode::Enter if self.active_tab == ActiveTab::Processes => {
                self.open_inspect_modal();
            }
            KeyCode::Char(c @ ('b' | 'n' | 'k' | 'a' | 'o' | 't'))
                if self.active_tab == ActiveTab::Processes =>
            {
                self.apply_manual_action(c);
            }
            KeyCode::Char('g') if self.active_tab == ActiveTab::TreeGroups => {
                self.show_app_groups = !self.show_app_groups;
                self.tree_scroll = 0;
            }
            KeyCode::Char('l') if self.active_tab == ActiveTab::Ports => {
                self.ports_listening_only = !self.ports_listening_only;
                self.port_scroll = 0;
            }
            _ => {}
        }
        false
    }

    pub(super) fn move_selection(&mut self, delta: isize) {
        match self.active_tab {
            ActiveTab::Processes => {
                let list = self.filtered_sorted_processes();
                let len = list.len();
                if len == 0 {
                    self.proc_table_state.select(None);
                    self.selected_identity = None;
                    return;
                }
                let cur = self.proc_table_state.selected().unwrap_or(0) as isize;
                let next = (cur + delta).clamp(0, len.saturating_sub(1) as isize) as usize;
                let picked_id = list[next].identity;
                self.proc_table_state.select(Some(next));
                self.selected_identity = Some(picked_id);
            }
            ActiveTab::TreeGroups => {
                self.tree_scroll = self.tree_scroll.saturating_add_signed(delta);
            }
            ActiveTab::Ports => {
                self.port_scroll = self.port_scroll.saturating_add_signed(delta);
            }
            ActiveTab::Governor => {
                self.gov_scroll = self.gov_scroll.saturating_add_signed(delta);
            }
        }
    }
}
