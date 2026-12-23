//! Secondary desktop views (`Performance`, `Activity`, `Diagnostics`) for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Separated from [`super::draw`] so every Rust source file stays well below the 900 LOC gate,
//! supporting both Light & Dark OKLCH themes and bilingual VI/EN localization.

use taskgov_policy::DecisionOutcome;
use taskgov_sys::{DrawOp, FontTier};

use super::charts::{draw_budget_ruler, draw_line_chart, push_text};
use super::draw::draw_button;
use super::i18n::{outcome_label, plain_action, strings, Locale};
use super::icons::draw_chevron_right;
use super::theme::{HitRect, HitTarget};
use super::GuiApp;
use crate::format::{fmt_rate, truncate_str};

impl GuiApp {
    pub(super) fn draw_performance_view(
        &self,
        ops: &mut Vec<DrawOp>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let s = self.snapshot.sample;
        let hist = self.history_samples();
        let gap = 12;
        let per_core_h = if !self.snapshot.per_core_cpu_percent.is_empty() {
            72
        } else {
            0
        };
        if per_core_h > 0 {
            self.draw_per_core_strip(ops, x, y, w, per_core_h);
        }
        let charts_y = y + if per_core_h > 0 { per_core_h + gap } else { 0 };
        let charts_h = (h - (charts_y - y)).max(360);
        let col_w = (w - gap) / 2;
        let row_h = ((charts_h - gap * 2) / 3).max(114);

        let cpu_v: Vec<f64> = hist.iter().map(|v| v.total_cpu_percent as f64).collect();
        let ram_v: Vec<f64> = hist.iter().map(|v| v.memory_load_percent as f64).collect();
        let gpu_v: Vec<f64> = if s.gpu_percent.is_some() {
            hist.iter()
                .map(|v| v.gpu_percent.unwrap_or(0.0) as f64)
                .collect()
        } else {
            Vec::new()
        };
        let disk_v: Vec<f64> = hist
            .iter()
            .map(|v| v.total_io_read_bps.saturating_add(v.total_io_write_bps) as f64 / 1024.0)
            .collect();
        let net_v: Vec<f64> = hist
            .iter()
            .map(|v| v.net_rx_bps.saturating_add(v.net_tx_bps) as f64 / 1024.0)
            .collect();

        let ram_used = s.used_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let ram_tot = s.total_phys_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        let disk_max = disk_v.iter().copied().fold(64.0f64, f64::max);
        let net_max = net_v.iter().copied().fold(32.0f64, f64::max);

        let ts = self.snapshot.thread_states;
        let cpu_sub = match self.prefs.locale {
            Locale::Vi => format!(
                "{} tiến trình • {} luồng ({} chạy, {} chờ khóa)",
                s.process_count, s.thread_count, ts.running, ts.waiting_sync
            ),
            Locale::En => format!(
                "{} procs • {} threads ({} run, {} sync-wait)",
                s.process_count, s.thread_count, ts.running, ts.waiting_sync
            ),
        };
        let ram_sub = match self.prefs.locale {
            Locale::Vi => format!("Đang dùng {ram_used:.1} GB / {ram_tot:.1} GB"),
            Locale::En => format!("{ram_used:.1} GB used of {ram_tot:.1} GB"),
        };

        draw_line_chart(
            ops,
            &pal,
            x,
            charts_y,
            col_w,
            row_h,
            t.metric_cpu,
            &format!("{:.1}%", s.total_cpu_percent),
            &cpu_sub,
            &cpu_v,
            100.0,
            Some(80.0),
            "%",
            self.cursor_pos,
        );
        draw_line_chart(
            ops,
            &pal,
            x + col_w + gap,
            charts_y,
            w - col_w - gap,
            row_h,
            t.metric_memory,
            &format!("{}%", s.memory_load_percent),
            &ram_sub,
            &ram_v,
            100.0,
            Some(85.0),
            "%",
            self.cursor_pos,
        );

        let y1 = charts_y + row_h + gap;
        let gpu_sub = match s.gpu_percent {
            Some(_) => {
                let m = s
                    .gpu_dedicated_used_bytes
                    .unwrap_or(0)
                    .max(s.gpu_shared_used_bytes.unwrap_or(0)) as f64
                    / (1024.0 * 1024.0);
                let eng_txt: String = self
                    .snapshot
                    .gpu_engines
                    .iter()
                    .take(2)
                    .map(|e| format!("{} {:.0}%", e.name, e.utilization_percent))
                    .collect::<Vec<_>>()
                    .join(" · ");
                if eng_txt.is_empty() {
                    match self.prefs.locale {
                        Locale::Vi => format!("{m:.0} MiB bộ nhớ đồ họa"),
                        Locale::En => format!("{m:.0} MiB graphics memory"),
                    }
                } else {
                    format!("{m:.0} MiB  •  {eng_txt}")
                }
            }
            None => t.no_gpu_counter.into(),
        };
        draw_line_chart(
            ops,
            &pal,
            x,
            y1,
            col_w,
            row_h,
            t.metric_gpu,
            &s.gpu_percent
                .map(|p| format!("{p:.1}%"))
                .unwrap_or_else(|| "—".into()),
            &gpu_sub,
            &gpu_v,
            100.0,
            Some(80.0),
            "%",
            self.cursor_pos,
        );
        draw_line_chart(
            ops,
            &pal,
            x + col_w + gap,
            y1,
            w - col_w - gap,
            row_h,
            t.metric_disk,
            &fmt_rate(s.total_io_read_bps.saturating_add(s.total_io_write_bps)),
            &format!(
                "{} {}   {} {}",
                t.read_lbl,
                fmt_rate(s.total_io_read_bps),
                t.write_lbl,
                fmt_rate(s.total_io_write_bps)
            ),
            &disk_v,
            disk_max,
            None,
            "KiB/s",
            self.cursor_pos,
        );

        let y2 = y1 + row_h + gap;
        draw_line_chart(
            ops,
            &pal,
            x,
            y2,
            w,
            (h - (y2 - y)).max(120),
            t.metric_network,
            &fmt_rate(s.net_rx_bps.saturating_add(s.net_tx_bps)),
            &format!(
                "{} {}   {} {}",
                t.download_lbl,
                fmt_rate(s.net_rx_bps),
                t.upload_lbl,
                fmt_rate(s.net_tx_bps)
            ),
            &net_v,
            net_max,
            None,
            "KiB/s",
            self.cursor_pos,
        );
    }

    pub(super) fn draw_activity_view(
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
        let decisions = self.decisions();
        if decisions.is_empty() {
            push_text(
                ops,
                x,
                y + 40,
                w,
                24,
                t.activity_empty_title,
                pal.ink_primary,
                true,
                false,
                FontTier::Body,
                false,
            );
            push_text(
                ops,
                x,
                y + 68,
                w,
                20,
                t.activity_empty_desc,
                pal.ink_muted,
                false,
                false,
                FontTier::Body,
                false,
            );
            return;
        }

        push_text(
            ops,
            x,
            y,
            w,
            18,
            t.activity_click_hint,
            pal.ink_muted,
            false,
            false,
            FontTier::Small,
            false,
        );
        let list_y = y + 26;
        let row_h = 46;
        let max_rows = ((h - 26) / row_h).max(1) as usize;
        for (i, d) in decisions.iter().take(max_rows).enumerate() {
            let ry = list_y + (i as i32) * row_h;
            let hovered = d.pid.is_some_and(|pid| {
                self.hovered_target == Some(HitTarget::InspectRow { row: i, pid })
            });
            if hovered {
                ops.push(DrawOp::RoundRect {
                    x,
                    y: ry,
                    w,
                    h: row_h - 2,
                    radius: 6,
                    fill: Some(pal.bg_hover),
                    stroke: None,
                });
            }
            if let Some(pid) = d.pid {
                hits.push(HitRect {
                    x,
                    y: ry,
                    w,
                    h: row_h - 2,
                    target: HitTarget::InspectRow { row: i, pid },
                });
            }
            let tag = outcome_label(&d.outcome, self.prefs.locale);
            let col = match d.outcome {
                DecisionOutcome::Applied | DecisionOutcome::Failed(_) => pal.signal_red,
                DecisionOutcome::DryRunLogged => pal.ink_secondary,
                _ => pal.ink_muted,
            };
            push_text(
                ops,
                x + 8,
                ry + 4,
                w - 140,
                20,
                &format!(
                    "{} — {}",
                    d.process_name,
                    plain_action(&d.action, self.prefs.locale)
                ),
                pal.ink_primary,
                false,
                false,
                FontTier::Body,
                false,
            );
            let pid_lbl = d
                .pid
                .map(|p| format!("PID {p}"))
                .unwrap_or_else(|| t.system_lbl.into());
            push_text(
                ops,
                x + 8,
                ry + 24,
                w - 140,
                16,
                &pid_lbl,
                pal.ink_muted,
                false,
                true,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                x + w - 124,
                ry + 12,
                96,
                18,
                tag,
                col,
                false,
                false,
                FontTier::Small,
                true,
            );
            if d.pid.is_some() {
                draw_chevron_right(
                    ops,
                    x + w - 12,
                    ry + row_h / 2 - 1,
                    if hovered {
                        pal.ink_primary
                    } else {
                        pal.ink_muted
                    },
                );
            }
            ops.push(DrawOp::Line {
                x1: x,
                y1: ry + row_h - 1,
                x2: x + w,
                y2: ry + row_h - 1,
                color: pal.border_subtle,
            });
        }
    }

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
        // Fixed horizontal budget: left(8) + proto(68) + 5 gutters(50) + state(96) + proc(152) + pid(64) + chevron(22) = 460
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
