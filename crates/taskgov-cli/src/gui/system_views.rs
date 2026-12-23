//! System-deep desktop views (`Wait Chains & All-Thread States`, `Startup Apps`, `Windows Services`)
//! for `wtm gui` (`#![forbid(unsafe_code)]`).
//!
//! Keeps every `.rs` module cleanly below the 900 LOC gate while delivering full Windows Task
//! Manager parity plus live cross-process Wait Chain Traversal and CPU Affinity controls.

use taskgov_core::{
    control_service, snapshot_startup_apps, snapshot_windows_services, toggle_startup_app,
    PortEntry, WindowsServiceEntry,
};
use taskgov_sys::{DrawOp, FontTier};

use super::charts::{push_text, push_text_centered};
use super::draw::{draw_button, draw_ghost_button};
use super::i18n::{strings, Locale};
use super::theme::{GuiView, HitRect, HitTarget, ServiceBtnKind, ServicesFilter};
use super::{GuiApp, GuiBackend};
use crate::format::{truncate_str, unix_now_ms};
use crate::service_ipc_ext::{
    fetch_startup_apps, fetch_windows_services, request_service_action, request_set_affinity,
    request_toggle_startup,
};

impl GuiApp {
    pub(super) fn filtered_ports(&self) -> Vec<&PortEntry> {
        self.ports_cache
            .iter()
            .filter(|p| {
                !self.ports_listen_only
                    || p.state
                        .as_deref()
                        .is_some_and(|s| s.eq_ignore_ascii_case("LISTEN"))
            })
            .collect()
    }

    pub(super) fn refresh_startup_now(&mut self) {
        self.startup_cache = match &self.backend {
            GuiBackend::ServiceClient { pipe, .. } => {
                fetch_startup_apps(pipe).unwrap_or_else(|_| snapshot_startup_apps())
            }
            GuiBackend::Standalone { .. } => snapshot_startup_apps(),
        };
    }

    pub(super) fn refresh_services_now(&mut self) {
        self.services_cache = match &self.backend {
            GuiBackend::ServiceClient { pipe, .. } => fetch_windows_services(pipe)
                .unwrap_or_else(|_| snapshot_windows_services().unwrap_or_default()),
            GuiBackend::Standalone { .. } => snapshot_windows_services().unwrap_or_default(),
        };
    }

    pub(super) fn filtered_services(&self) -> Vec<(usize, &WindowsServiceEntry)> {
        self.services_cache
            .iter()
            .enumerate()
            .filter(|(_, s)| match self.services_filter {
                ServicesFilter::All => true,
                ServicesFilter::Running => s.state == "Running",
                ServicesFilter::Stopped => s.state == "Stopped",
            })
            .collect()
    }

    pub(super) fn scroll_system_views(&mut self, delta: isize) {
        match self.active_view {
            GuiView::WaitChains => {
                let max_i = self
                    .wait_detail
                    .as_ref()
                    .map(|d| d.threads.len().saturating_sub(1))
                    .unwrap_or(0);
                self.wait_thread_scroll =
                    (self.wait_thread_scroll as isize + delta).clamp(0, max_i as isize) as usize;
            }
            GuiView::Startup => {
                let max_i = self.startup_cache.len().saturating_sub(1);
                self.startup_scroll =
                    (self.startup_scroll as isize + delta).clamp(0, max_i as isize) as usize;
            }
            GuiView::Services => {
                let max_i = self.filtered_services().len().saturating_sub(1);
                self.services_scroll =
                    (self.services_scroll as isize + delta).clamp(0, max_i as isize) as usize;
            }
            _ => {}
        }
    }

    pub(super) fn handle_system_view_click(&mut self, target: HitTarget) -> bool {
        match target {
            HitTarget::OpenWaitChainsFor(id) => {
                self.overlay = super::theme::GuiOverlay::None;
                self.terminate_confirm = None;
                self.select_view(GuiView::WaitChains);
                self.refresh_wait_detail_for(id);
                true
            }
            HitTarget::SelectWaitProcess(id) => {
                self.refresh_wait_detail_for(id);
                true
            }
            HitTarget::RefreshWaitDetail => {
                if let Some(id) = self.wait_selected {
                    self.refresh_wait_detail_for(id);
                } else {
                    self.ensure_wait_selection();
                }
                true
            }
            HitTarget::SetAffinityPreset(id, mask) => {
                let ct_opt = (id.creation_time_100ns > 0).then_some(id.creation_time_100ns);
                let res = match &mut self.backend {
                    GuiBackend::ServiceClient { pipe, .. } => {
                        request_set_affinity(pipe, id.pid, ct_opt, mask)
                    }
                    GuiBackend::Standalone { runtime, .. } => {
                        let r = runtime.execute_manual_set_affinity_verified(
                            id.pid,
                            ct_opt,
                            mask,
                            Some(&self.snapshot),
                            unix_now_ms(),
                        );
                        self.active_restraints = runtime.active_restraint_count();
                        self.enforced_restraints = runtime.enforced_restraint_count();
                        self.manual_restrained_pids = runtime.manual_restrained_pids();
                        Ok(r)
                    }
                };
                match res {
                    Ok(r) => {
                        self.set_toast(r.detail.clone(), r.ok);
                        if r.manually_restrained {
                            if !self.manual_restrained_pids.contains(&id.pid) {
                                self.manual_restrained_pids.push(id.pid);
                            }
                        } else {
                            self.manual_restrained_pids.retain(|&p| p != id.pid);
                        }
                        if r.ok {
                            let _ = self.refresh();
                            self.refresh_wait_detail_for(id);
                        }
                    }
                    Err(e) => self.set_toast(e, false),
                }
                true
            }
            HitTarget::RefreshStartup => {
                self.refresh_startup_now();
                true
            }
            HitTarget::ToggleStartupItem(idx) => {
                if let Some(item) = self.startup_cache.get(idx).cloned() {
                    let next = !item.enabled;
                    let res = match &self.backend {
                        GuiBackend::ServiceClient { pipe, .. } => {
                            request_toggle_startup(pipe, &item.scope, &item.name, next)
                        }
                        GuiBackend::Standalone { .. } => {
                            toggle_startup_app(&item.scope, &item.name, next)
                                .map_err(|e| e.to_string())
                        }
                    };
                    match res {
                        Ok(()) => {
                            let msg = match self.prefs.locale {
                                Locale::Vi => format!(
                                    "Đã {} mục khởi động {}",
                                    if next { "bật" } else { "tắt" },
                                    item.name
                                ),
                                Locale::En => format!(
                                    "{} startup item {}",
                                    if next { "Enabled" } else { "Disabled" },
                                    item.name
                                ),
                            };
                            self.set_toast(msg, true);
                            self.refresh_startup_now();
                        }
                        Err(e) => self.set_toast(e, false),
                    }
                }
                true
            }
            HitTarget::SetServicesFilter(f) => {
                self.services_filter = f;
                self.services_scroll = 0;
                true
            }
            HitTarget::RefreshServices => {
                self.refresh_services_now();
                true
            }
            HitTarget::ControlServiceRow(idx, btn) => {
                if let Some(svc) = self.services_cache.get(idx).cloned() {
                    let act = match btn {
                        ServiceBtnKind::Start => "start",
                        ServiceBtnKind::Stop => "stop",
                        ServiceBtnKind::Restart => "restart",
                    };
                    let res = match &self.backend {
                        GuiBackend::ServiceClient { pipe, .. } => {
                            request_service_action(pipe, &svc.service_name, act)
                        }
                        GuiBackend::Standalone { .. } => {
                            control_service(&svc.service_name, act).map_err(|e| e.to_string())
                        }
                    };
                    match res {
                        Ok(state) => {
                            self.set_toast(format!("{} -> {state}", svc.service_name), true);
                            self.refresh_services_now();
                        }
                        Err(e) => self.set_toast(e, false),
                    }
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn draw_startup_view(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let enabled_cnt = self.startup_cache.iter().filter(|s| s.enabled).count();
        let meta = match self.prefs.locale {
            Locale::Vi => format!(
                "{} mục khởi động ({} đang bật)  •  HKCU / HKLM / Startup Folder",
                self.startup_cache.len(),
                enabled_cnt
            ),
            Locale::En => format!(
                "{} startup entries ({} enabled)  •  HKCU / HKLM / Startup Folder",
                self.startup_cache.len(),
                enabled_cnt
            ),
        };
        push_text(
            ops,
            x,
            y + 4,
            w - 100,
            20,
            &meta,
            pal.ink_secondary,
            false,
            false,
            FontTier::Small,
            false,
        );
        draw_button(
            ops,
            hits,
            x + w - 88,
            y,
            88,
            26,
            t.ports_refresh,
            pal.bg_surface,
            pal.border_subtle,
            pal.ink_primary,
            HitTarget::RefreshStartup,
        );

        let tbl_y = y + 36;
        ops.push(DrawOp::RoundRect {
            x,
            y: tbl_y,
            w,
            h: (h - 36).max(160),
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        let btn_w = 92;
        let impact_w = 64;
        let loc_w = 112;
        let btn_x = x + w - 12 - btn_w;
        let imp_x = btn_x - 10 - impact_w;
        let loc_x = imp_x - 10 - loc_w;
        let name_w = (loc_x - (x + 14) - 10).max(100);

        let row_h = 34;
        let vis = (((h - 36) - 18) / row_h).max(1) as usize;
        let start = self
            .startup_scroll
            .min(self.startup_cache.len().saturating_sub(1));
        for (i, item) in self.startup_cache.iter().enumerate().skip(start).take(vis) {
            let ry = tbl_y + 10 + ((i - start) as i32) * row_h;
            push_text(
                ops,
                x + 14,
                ry + 2,
                name_w,
                16,
                &truncate_str(&item.name, 34),
                pal.ink_primary,
                true,
                false,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                x + 14,
                ry + 17,
                name_w,
                14,
                &truncate_str(&item.command, 56),
                pal.ink_muted,
                false,
                true,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                loc_x,
                ry + 8,
                loc_w,
                18,
                &truncate_str(&item.location, 16),
                pal.ink_secondary,
                false,
                false,
                FontTier::Small,
                false,
            );
            push_text_centered(
                ops,
                imp_x,
                ry + 8,
                impact_w,
                18,
                &item.impact_hint,
                if item.impact_hint == "High" {
                    pal.signal_red
                } else {
                    pal.ink_muted
                },
                item.impact_hint == "High",
                FontTier::Small,
            );
            draw_button(
                ops,
                hits,
                btn_x,
                ry + 5,
                btn_w,
                22,
                if item.enabled {
                    t.startup_enabled
                } else {
                    t.startup_disabled
                },
                if item.enabled {
                    pal.bg_elevated
                } else {
                    pal.bg_canvas
                },
                if item.enabled {
                    pal.signal_ok
                } else {
                    pal.border_subtle
                },
                if item.enabled {
                    pal.signal_ok
                } else {
                    pal.ink_muted
                },
                HitTarget::ToggleStartupItem(i),
            );
        }
    }

    pub(super) fn draw_services_view(
        &self,
        ops: &mut Vec<DrawOp>,
        hits: &mut Vec<HitRect>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let mut px = x;
        for (flt, lbl) in [
            (ServicesFilter::All, t.cat_all),
            (ServicesFilter::Running, t.svc_running),
            (ServicesFilter::Stopped, t.svc_stopped),
        ] {
            let active = self.services_filter == flt;
            let pw = 88;
            draw_ghost_button(
                ops,
                hits,
                px,
                y,
                pw,
                26,
                lbl,
                if active { Some(pal.bg_elevated) } else { None },
                if active {
                    pal.ink_primary
                } else {
                    pal.ink_secondary
                },
                HitTarget::SetServicesFilter(flt),
            );
            px += pw + 6;
        }
        let filtered = self.filtered_services();
        push_text(
            ops,
            px + 8,
            y + 5,
            (x + w - 96 - (px + 8)).max(60),
            18,
            &format!("{} / {}", filtered.len(), self.services_cache.len()),
            pal.ink_muted,
            false,
            true,
            FontTier::Small,
            false,
        );
        draw_button(
            ops,
            hits,
            x + w - 88,
            y,
            88,
            26,
            t.ports_refresh,
            pal.bg_surface,
            pal.border_subtle,
            pal.ink_primary,
            HitTarget::RefreshServices,
        );

        let tbl_y = y + 36;
        ops.push(DrawOp::RoundRect {
            x,
            y: tbl_y,
            w,
            h: (h - 36).max(160),
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        let act_w = 166;
        let state_w = 74;
        let pid_w = 56;
        let act_x = x + w - 12 - act_w;
        let state_x = act_x - 8 - state_w;
        let pid_x = state_x - 8 - pid_w;
        let name_w = (pid_x - (x + 14) - 8).max(110);

        let row_h = 30;
        let vis = (((h - 36) - 16) / row_h).max(1) as usize;
        let start = self.services_scroll.min(filtered.len().saturating_sub(1));
        for (slot, (orig_idx, svc)) in filtered.iter().skip(start).take(vis).enumerate() {
            let ry = tbl_y + 8 + (slot as i32) * row_h;
            push_text(
                ops,
                x + 14,
                ry + 2,
                name_w,
                16,
                &truncate_str(&format!("{} — {}", svc.service_name, svc.display_name), 48),
                pal.ink_primary,
                svc.state == "Running",
                false,
                FontTier::Small,
                false,
            );
            let pid_str = svc.pid.map(|p| p.to_string()).unwrap_or_else(|| "—".into());
            push_text(
                ops,
                pid_x,
                ry + 4,
                pid_w,
                18,
                &pid_str,
                pal.ink_muted,
                false,
                true,
                FontTier::Small,
                true,
            );
            push_text_centered(
                ops,
                state_x,
                ry + 4,
                state_w,
                18,
                if svc.state == "Running" {
                    t.svc_running
                } else {
                    t.svc_stopped
                },
                if svc.state == "Running" {
                    pal.signal_ok
                } else {
                    pal.ink_muted
                },
                false,
                FontTier::Small,
            );
            if svc.protected {
                push_text_centered(
                    ops,
                    act_x,
                    ry + 4,
                    act_w,
                    18,
                    t.svc_protected,
                    pal.ink_muted,
                    false,
                    FontTier::Small,
                );
            } else if svc.state == "Running" {
                draw_button(
                    ops,
                    hits,
                    act_x,
                    ry + 3,
                    54,
                    22,
                    t.svc_stop,
                    pal.bg_canvas,
                    pal.border_subtle,
                    pal.signal_red,
                    HitTarget::ControlServiceRow(*orig_idx, ServiceBtnKind::Stop),
                );
                draw_button(
                    ops,
                    hits,
                    act_x + 58,
                    ry + 3,
                    108,
                    22,
                    t.svc_restart,
                    pal.bg_canvas,
                    pal.border_subtle,
                    pal.ink_secondary,
                    HitTarget::ControlServiceRow(*orig_idx, ServiceBtnKind::Restart),
                );
            } else {
                draw_button(
                    ops,
                    hits,
                    act_x + 74,
                    ry + 3,
                    92,
                    22,
                    t.svc_start,
                    pal.bg_elevated,
                    pal.border_subtle,
                    pal.ink_primary,
                    HitTarget::ControlServiceRow(*orig_idx, ServiceBtnKind::Start),
                );
            }
        }
    }
}
