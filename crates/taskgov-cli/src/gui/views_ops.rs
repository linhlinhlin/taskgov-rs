//! `Ports` and `Diagnostics` desktop views for `wtm gui` (`#![forbid(unsafe_code)]`).

use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_budget_ruler, push_text};
use super::draw::draw_button;
use super::i18n::{strings, Locale};
use super::icons::draw_chevron_right;
use super::theme::{HitRect, HitTarget};
use super::GuiApp;
use crate::format::truncate_str;

impl GuiApp {
    pub(super) fn draw_ports_view(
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
        let filtered = self.filtered_ports();

        let toggle_hov = self.hovered_target == Some(HitTarget::TogglePortsListen);
        draw_button(
            ops,
            hits,
            x,
            y,
            156,
            30,
            if self.ports_listen_only {
                t.ports_listen_only
            } else {
                t.ports_all
            },
            if self.ports_listen_only || toggle_hov {
                pal.bg_elevated
            } else {
                pal.bg_surface
            },
            if self.ports_listen_only {
                pal.accent_focus
            } else {
                pal.border_hair
            },
            pal.ink_primary,
            HitTarget::TogglePortsListen,
        );
        let ref_hov = self.hovered_target == Some(HitTarget::RefreshPorts);
        draw_button(
            ops,
            hits,
            x + 166,
            y,
            96,
            30,
            t.ports_refresh,
            if ref_hov {
                pal.bg_elevated
            } else {
                pal.bg_surface
            },
            pal.border_hair,
            pal.ink_secondary,
            HitTarget::RefreshPorts,
        );
        let cnt_txt = match self.prefs.locale {
            Locale::Vi => format!("{} / {} cổng mạng", filtered.len(), self.ports_cache.len()),
            Locale::En => format!("{} / {} endpoints", filtered.len(), self.ports_cache.len()),
        };
        push_text(
            ops,
            x + 276,
            y + 6,
            w - 276,
            18,
            &cnt_txt,
            pal.ink_muted,
            false,
            true,
            FontTier::Small,
            true,
        );

        let tbl_y = y + 44;
        let col_proto_w = 68;
        let col_pid_w = 64;
        let col_state_w = 96;
        let col_proc_target_w = 152;
        let rem_w = (w - 460).max(160);
        let col_local_w = rem_w / 2;
        let col_remote_w = rem_w - col_local_w;

        let col_proto_x = x + 8;
        let col_local_x = col_proto_x + col_proto_w + 10;
        let col_remote_x = col_local_x + col_local_w + 10;
        let col_state_x = col_remote_x + col_remote_w + 10;
        let col_proc_x = col_state_x + col_state_w + 10;
        let col_pid_x = x + w - col_pid_w - 22;
        let col_proc_w = (col_pid_x - 10 - col_proc_x).clamp(80, col_proc_target_w);

        for (hx, hw, lbl, right) in [
            (col_proto_x, col_proto_w, t.ports_col_proto, false),
            (col_local_x, col_local_w, t.ports_col_local, false),
            (col_remote_x, col_remote_w, t.ports_col_remote, false),
            (col_state_x, col_state_w, t.ports_col_state, false),
            (col_proc_x, col_proc_w, t.col_process, false),
            (col_pid_x, col_pid_w, t.col_pid, true),
        ] {
            push_text(
                ops,
                hx,
                tbl_y + 4,
                hw,
                20,
                lbl,
                pal.ink_muted,
                false,
                false,
                FontTier::Small,
                right,
            );
        }
        ops.push(DrawOp::Line {
            x1: x,
            y1: tbl_y + 28,
            x2: x + w,
            y2: tbl_y + 28,
            color: pal.border_hair,
        });

        if filtered.is_empty() {
            push_text(
                ops,
                col_proto_x,
                tbl_y + 46,
                w - 20,
                22,
                t.ports_empty,
                pal.ink_muted,
                false,
                false,
                FontTier::Body,
                false,
            );
            return;
        }

        let row_h = 28;
        let max_vis = ((h - 78) / row_h).max(1) as usize;
        let start = self.ports_scroll.min(filtered.len().saturating_sub(1));
        for (i, port) in filtered.iter().skip(start).take(max_vis).enumerate() {
            let abs_row = start + i;
            let ry = tbl_y + 34 + (i as i32) * row_h;
            let hovered = port.pid > 0
                && self.hovered_target
                    == Some(HitTarget::InspectRow {
                        row: abs_row,
                        pid: port.pid,
                    });
            if hovered {
                ops.push(DrawOp::RoundRect {
                    x,
                    y: ry,
                    w,
                    h: row_h - 2,
                    radius: 5,
                    fill: Some(pal.bg_hover),
                    stroke: None,
                });
            }
            if port.pid > 0 {
                hits.push(HitRect {
                    x,
                    y: ry,
                    w,
                    h: row_h - 2,
                    target: HitTarget::InspectRow {
                        row: abs_row,
                        pid: port.pid,
                    },
                });
            }
            let local = format!("{}:{}", port.local_addr, port.local_port);
            let remote = match (&port.remote_addr, port.remote_port) {
                (Some(addr), Some(rp)) if rp > 0 => format!("{addr}:{rp}"),
                _ => "—".into(),
            };
            let state = port.state.as_deref().unwrap_or("—");
            let is_listen = state.eq_ignore_ascii_case("LISTEN");

            push_text(
                ops,
                col_proto_x,
                ry + 4,
                col_proto_w,
                18,
                &port.protocol,
                pal.ink_secondary,
                true,
                true,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                col_local_x,
                ry + 4,
                col_local_w,
                18,
                &truncate_str(&local, 28),
                pal.ink_primary,
                false,
                true,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                col_remote_x,
                ry + 4,
                col_remote_w,
                18,
                &truncate_str(&remote, 28),
                pal.ink_muted,
                false,
                true,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                col_state_x,
                ry + 4,
                col_state_w,
                18,
                state,
                if is_listen {
                    pal.signal_ok
                } else {
                    pal.ink_secondary
                },
                is_listen,
                true,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                col_proc_x,
                ry + 4,
                col_proc_w,
                18,
                &truncate_str(&port.process_name, 22),
                pal.ink_primary,
                false,
                false,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                col_pid_x,
                ry + 4,
                col_pid_w,
                18,
                &port.pid.to_string(),
                pal.ink_muted,
                false,
                true,
                FontTier::Small,
                true,
            );
            if port.pid > 0 {
                draw_chevron_right(
                    ops,
                    x + w - 8,
                    ry + row_h / 2 - 1,
                    if hovered {
                        pal.ink_primary
                    } else {
                        pal.ink_muted
                    },
                );
            }
        }
    }

    pub(super) fn draw_diagnostics_view(
        &self,
        ops: &mut Vec<DrawOp>,
        x: i32,
        y: i32,
        w: i32,
        _h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let s = self.snapshot.sample;
        let (q_hat, budget, cusum) = s
            .conformal_latency
            .map(|c| (c.conformal_upper_ms, c.budget_ms, c.e_cusum_value))
            .unwrap_or((0.0, 2.0, 0.0));
        let displayed_q = self.motion.ruler_q_hat.value().max(0.0);

        ops.push(DrawOp::RoundRect {
            x,
            y,
            w,
            h: 112,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        push_text(
            ops,
            x + 20,
            y + 16,
            280,
            22,
            t.diag_gate_title,
            pal.ink_primary,
            true,
            false,
            FontTier::Body,
            false,
        );
        let q_label = match self.prefs.locale {
            Locale::Vi => format!("q_hat {q_hat:.2} ms / ngưỡng {budget:.1} ms"),
            Locale::En => format!("q_hat {q_hat:.2} ms / budget {budget:.1} ms"),
        };
        push_text(
            ops,
            x + w - 300,
            y + 16,
            280,
            22,
            &q_label,
            if q_hat > budget {
                pal.signal_red
            } else {
                pal.ink_primary
            },
            false,
            true,
            FontTier::Body,
            true,
        );
        draw_budget_ruler(ops, &pal, x + 20, y + 52, w - 40, displayed_q, budget);

        let foot_txt = match self.prefs.locale {
            Locale::Vi => format!(
                "e-CUSUM {cusum:.2}     Tiến trình chặn uPIP {}     Chu trình khóa chết {}",
                self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
                self.snapshot.wct_dependency.deadlock_cycle_pids.len()
            ),
            Locale::En => format!(
                "e-CUSUM {cusum:.2}     uPIP blockers {}     Deadlock cycles {}",
                self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
                self.snapshot.wct_dependency.deadlock_cycle_pids.len()
            ),
        };
        push_text(
            ops,
            x + 20,
            y + 82,
            w - 40,
            18,
            &foot_txt,
            pal.ink_muted,
            false,
            true,
            FontTier::Small,
            false,
        );

        let svc_mib = s.self_kpi.rss_bytes as f64 / (1024.0 * 1024.0);
        let gui_mib = self.ui_rss_bytes as f64 / (1024.0 * 1024.0);
        let rows = [
            (
                t.diag_conn,
                if self.is_service_client() {
                    t.diag_conn_ipc.to_string()
                } else {
                    t.diag_conn_standalone.to_string()
                },
            ),
            (
                t.diag_svc_overhead,
                format!("{:.2}% CPU   {svc_mib:.1} MiB RSS", s.self_kpi.cpu_percent),
            ),
            (
                t.diag_gui_footprint,
                match self.prefs.locale {
                    Locale::Vi => format!(
                        "{gui_mib:.1} MiB RSS   {} handle   {} đối tượng GDI",
                        self.ui_handles, self.ui_gdi_objects
                    ),
                    Locale::En => format!(
                        "{gui_mib:.1} MiB RSS   {} handles   {} GDI objects",
                        self.ui_handles, self.ui_gdi_objects
                    ),
                },
            ),
            (
                t.diag_restrained,
                match self.prefs.locale {
                    Locale::Vi => format!(
                        "{} đang áp dụng   {} đang theo dõi",
                        self.enforced_restraints, self.active_restraints
                    ),
                    Locale::En => format!(
                        "{} enforced   {} tracked",
                        self.enforced_restraints, self.active_restraints
                    ),
                },
            ),
            (
                t.diag_cores,
                match self.prefs.locale {
                    Locale::Vi => format!("{} luồng xử lý logic", self.topology_logical_count()),
                    Locale::En => format!("{} logical cores", self.topology_logical_count()),
                },
            ),
        ];

        let mut ry = y + 136;
        for (k, v) in rows {
            push_text(
                ops,
                x,
                ry,
                220,
                22,
                k,
                pal.ink_muted,
                false,
                false,
                FontTier::Body,
                false,
            );
            push_text(
                ops,
                x + 230,
                ry,
                w - 230,
                22,
                &v,
                pal.ink_primary,
                false,
                true,
                FontTier::Body,
                false,
            );
            ops.push(DrawOp::Line {
                x1: x,
                y1: ry + 32,
                x2: x + w,
                y2: ry + 32,
                color: pal.border_subtle,
            });
            ry += 40;
        }
    }
}
