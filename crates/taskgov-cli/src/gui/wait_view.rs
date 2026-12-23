//! Live All-Thread States, Windows Wait Chain Traversal (WCT), Deadlock Isolation, and CPU
//! Affinity Explorer view (`WaitChains`) for `wtm gui` (`#![forbid(unsafe_code)]`).

use taskgov_core::{inspect_process_wait_detail, ProcessIdentity};
use taskgov_sys::{DrawOp, FontTier};

use super::charts::push_text;
use super::draw::draw_button;
use super::i18n::{strings, Locale};
use super::theme::{HitRect, HitTarget};
use super::{GuiApp, GuiBackend};
use crate::format::truncate_str;
use crate::service_ipc_ext::fetch_wait_detail;

impl GuiApp {
    pub(super) fn refresh_wait_detail_for(&mut self, id: ProcessIdentity) {
        self.wait_selected = Some(id);
        self.wait_thread_scroll = 0;
        let proc_name = self
            .snapshot
            .processes
            .iter()
            .find(|p| p.identity == id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("PID {}", id.pid));
        let ct_opt = (id.creation_time_100ns > 0).then_some(id.creation_time_100ns);
        self.wait_detail = match &self.backend {
            GuiBackend::ServiceClient { pipe, .. } => {
                fetch_wait_detail(pipe, id.pid, ct_opt, false).ok()
            }
            GuiBackend::Standalone { .. } => {
                inspect_process_wait_detail(id.pid, ct_opt, &proc_name, false).ok()
            }
        };
    }

    pub(super) fn ensure_wait_selection(&mut self) {
        let valid = self
            .wait_selected
            .is_some_and(|id| self.snapshot.processes.iter().any(|p| p.identity == id));
        if !valid {
            let pick = self
                .snapshot
                .processes
                .iter()
                .filter(|p| p.identity.pid > 4)
                .max_by(|a, b| {
                    a.thread_states
                        .waiting_sync
                        .cmp(&b.thread_states.waiting_sync)
                        .then_with(|| a.thread_count.cmp(&b.thread_count))
                        .then_with(|| a.cpu_percent.total_cmp(&b.cpu_percent))
                })
                .map(|p| p.identity);
            if let Some(id) = pick {
                self.refresh_wait_detail_for(id);
            }
        }
    }

    pub(super) fn draw_wait_chains_view(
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
        let ts = self.snapshot.thread_states;
        let tot = ts.total.max(1) as f64;

        // 1. All-Thread States System Matrix Card (0-syscall live NT KTHREAD_STATE + KWAIT_REASON)
        let top_h = 98;
        ops.push(DrawOp::RoundRect {
            x,
            y,
            w,
            h: top_h,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        let head_lbl = match self.prefs.locale {
            Locale::Vi => format!(
                "Toàn bộ trạng thái luồng & vòng đợi nhân Windows ({} luồng)  •  uPIP: {}  •  Deadlock: {}",
                ts.total,
                self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
                self.snapshot.wct_dependency.deadlock_cycle_pids.len()
            ),
            Locale::En => format!(
                "System-wide Windows thread states & wait queues ({} threads)  •  uPIP: {}  •  Deadlocks: {}",
                ts.total,
                self.snapshot.wct_dependency.acyclic_blocker_pids.len(),
                self.snapshot.wct_dependency.deadlock_cycle_pids.len()
            ),
        };
        push_text(
            ops,
            x + 14,
            y + 10,
            w - 110,
            18,
            &head_lbl,
            pal.ink_primary,
            true,
            false,
            FontTier::Small,
            false,
        );
        draw_button(
            ops,
            hits,
            x + w - 92,
            y + 8,
            78,
            24,
            t.ports_refresh,
            pal.bg_elevated,
            pal.border_subtle,
            pal.ink_primary,
            HitTarget::RefreshWaitDetail,
        );

        let bar_x = x + 14;
        let bar_y = y + 36;
        let bar_w = w - 28;
        ops.push(DrawOp::RoundRect {
            x: bar_x,
            y: bar_y,
            w: bar_w,
            h: 10,
            radius: 5,
            fill: Some(pal.bg_canvas),
            stroke: None,
        });
        let segs = [
            (ts.running, pal.signal_ok, t.st_running),
            (ts.ready, pal.accent_focus, t.st_ready),
            (ts.waiting_sync, pal.ink_primary, t.st_sync_wait),
            (ts.waiting_delay, pal.border_strong, t.st_delay),
            (ts.waiting_io, pal.ink_muted, t.st_io_wait),
            (ts.suspended, pal.signal_red, t.st_suspended),
        ];
        let mut sx = bar_x;
        for (cnt, col, _) in segs {
            if cnt == 0 {
                continue;
            }
            let sw = ((cnt as f64 / tot) * bar_w as f64).round() as i32;
            let draw_w = sw.max(3).min(bar_x + bar_w - sx);
            if draw_w > 0 {
                ops.push(DrawOp::FillRect {
                    x: sx,
                    y: bar_y,
                    w: draw_w,
                    h: 10,
                    color: col,
                });
                sx += draw_w;
            }
        }
        let col_w = (w - 28) / 3;
        for (idx, (cnt, col, lbl)) in segs.iter().enumerate() {
            let col_idx = (idx % 3) as i32;
            let row_idx = (idx / 3) as i32;
            let lx = x + 14 + col_idx * col_w;
            let ly = y + 54 + row_idx * 19;
            ops.push(DrawOp::Circle {
                cx: lx + 4,
                cy: ly + 8,
                r: 3,
                fill: Some(*col),
                stroke: None,
            });
            push_text(
                ops,
                lx + 12,
                ly,
                col_w - 16,
                16,
                &format!("{lbl}: {cnt}"),
                pal.ink_secondary,
                false,
                true,
                FontTier::Small,
                false,
            );
        }

        // 2. Two-column body: Left = Waiting/Blocked Processes, Right = Live WCT + Affinity + Threads
        let body_y = y + top_h + 12;
        let body_h = (h - top_h - 12).max(200);
        let left_w = ((w - 12) * 38 / 100).max(220);
        let right_x = x + left_w + 12;
        let right_w = w - left_w - 12;

        ops.push(DrawOp::RoundRect {
            x,
            y: body_y,
            w: left_w,
            h: body_h,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        let left_title = match self.prefs.locale {
            Locale::Vi => "Tiến trình có nhiều luồng chờ / khóa",
            Locale::En => "Processes by sync-wait & thread queues",
        };
        push_text(
            ops,
            x + 12,
            body_y + 10,
            left_w - 24,
            18,
            left_title,
            pal.ink_muted,
            true,
            false,
            FontTier::Small,
            false,
        );

        let mut ranked: Vec<_> = self
            .snapshot
            .processes
            .iter()
            .filter(|p| p.identity.pid > 4)
            .collect();
        ranked.sort_by(|a, b| {
            let a_dead = self
                .snapshot
                .wct_dependency
                .deadlock_cycle_pids
                .contains(&a.identity.pid);
            let b_dead = self
                .snapshot
                .wct_dependency
                .deadlock_cycle_pids
                .contains(&b.identity.pid);
            let a_blk = self
                .snapshot
                .wct_dependency
                .acyclic_blocker_pids
                .contains(&a.identity.pid);
            let b_blk = self
                .snapshot
                .wct_dependency
                .acyclic_blocker_pids
                .contains(&b.identity.pid);
            b_dead
                .cmp(&a_dead)
                .then_with(|| b_blk.cmp(&a_blk))
                .then_with(|| {
                    b.thread_states
                        .waiting_sync
                        .cmp(&a.thread_states.waiting_sync)
                })
                .then_with(|| b.thread_count.cmp(&a.thread_count))
        });

        let row_h = 28;
        let max_rows = ((body_h - 38) / row_h).max(1) as usize;
        for (i, p) in ranked.iter().take(max_rows).enumerate() {
            let ry = body_y + 32 + (i as i32) * row_h;
            let sel = self.wait_selected == Some(p.identity);
            let hov = self.hovered_target == Some(HitTarget::SelectWaitProcess(p.identity));
            if sel || hov {
                ops.push(DrawOp::RoundRect {
                    x: x + 6,
                    y: ry,
                    w: left_w - 12,
                    h: row_h - 2,
                    radius: 6,
                    fill: Some(if sel { pal.bg_elevated } else { pal.bg_hover }),
                    stroke: None,
                });
            }
            push_text(
                ops,
                x + 12,
                ry + 4,
                left_w - 104,
                18,
                &truncate_str(&format!("{} ({})", p.name, p.identity.pid), 26),
                if sel {
                    pal.ink_primary
                } else {
                    pal.ink_secondary
                },
                sel,
                false,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                x + left_w - 92,
                ry + 4,
                80,
                18,
                &format!("{}S / {}T", p.thread_states.waiting_sync, p.thread_count),
                if p.thread_states.suspended > 0 {
                    pal.signal_red
                } else {
                    pal.ink_muted
                },
                false,
                true,
                FontTier::Small,
                true,
            );
            hits.push(HitRect {
                x: x + 6,
                y: ry,
                w: left_w - 12,
                h: row_h - 2,
                target: HitTarget::SelectWaitProcess(p.identity),
            });
        }

        // Right detail panel
        ops.push(DrawOp::RoundRect {
            x: right_x,
            y: body_y,
            w: right_w,
            h: body_h,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        if let Some(ref d) = self.wait_detail {
            let sel_id = self.wait_selected.unwrap_or(ProcessIdentity {
                pid: d.pid,
                creation_time_100ns: 0,
            });
            push_text(
                ops,
                right_x + 14,
                body_y + 10,
                right_w - 28,
                20,
                &format!(
                    "{} (PID {})  •  {} blocked  •  {} deadlocks",
                    d.process_name, d.pid, d.blocked_count, d.deadlock_count
                ),
                if d.deadlock_count > 0 {
                    pal.signal_red
                } else {
                    pal.ink_primary
                },
                true,
                false,
                FontTier::Small,
                false,
            );
            let sys_m = d.system_affinity_mask.unwrap_or(0xFF).max(1);
            let cur_m = d.affinity_mask.unwrap_or(sys_m);
            let half_m = {
                let mut m = 0u64;
                let want = (sys_m.count_ones().max(1) / 2).max(1);
                let mut kept = 0u32;
                for bit in 0..64 {
                    if (sys_m & (1u64 << bit)) != 0 {
                        m |= 1u64 << bit;
                        kept += 1;
                        if kept >= want {
                            break;
                        }
                    }
                }
                m.max(1)
            };
            let one_m = 1u64 << sys_m.trailing_zeros();
            push_text(
                ops,
                right_x + 14,
                body_y + 34,
                (right_w - 220).max(110),
                18,
                &format!("CPU Affinity: 0x{cur_m:X} / 0x{sys_m:X}"),
                pal.ink_secondary,
                false,
                true,
                FontTier::Small,
                false,
            );
            let ax = right_x + right_w - 196;
            for (i, (lbl, mask)) in [("All", sys_m), ("50%", half_m), ("1C", one_m)]
                .iter()
                .enumerate()
            {
                let bx = ax + (i as i32) * 62;
                let active = cur_m == *mask;
                draw_button(
                    ops,
                    hits,
                    bx,
                    body_y + 31,
                    56,
                    22,
                    lbl,
                    if active {
                        pal.bg_elevated
                    } else {
                        pal.bg_canvas
                    },
                    if active {
                        pal.accent_focus
                    } else {
                        pal.border_subtle
                    },
                    if active {
                        pal.ink_primary
                    } else {
                        pal.ink_secondary
                    },
                    HitTarget::SetAffinityPreset(sel_id, *mask),
                );
            }

            let mut cy = body_y + 60;
            let chain_title = match self.prefs.locale {
                Locale::Vi => "Chuỗi chờ khóa trực tiếp (Windows Wait Chain Traversal)",
                Locale::En => "Live lock wait chains (Windows Wait Chain Traversal)",
            };
            push_text(
                ops,
                right_x + 14,
                cy,
                right_w - 28,
                16,
                chain_title,
                pal.ink_muted,
                false,
                false,
                FontTier::Small,
                false,
            );
            cy += 18;
            let interesting: Vec<_> = d
                .wait_chains
                .iter()
                .filter(|c| c.nodes.len() > 1 || c.is_deadlock_cycle)
                .take(3)
                .collect();
            if interesting.is_empty() {
                let none_lbl = match self.prefs.locale {
                    Locale::Vi => "Không phát hiện luồng nào bị chặn chéo hay deadlock.",
                    Locale::En => "No cross-thread lock contention or deadlock cycles detected.",
                };
                push_text(
                    ops,
                    right_x + 14,
                    cy,
                    right_w - 28,
                    16,
                    none_lbl,
                    pal.signal_ok,
                    false,
                    false,
                    FontTier::Small,
                    false,
                );
                cy += 22;
            } else {
                for ch in interesting {
                    let path_txt: String = ch
                        .nodes
                        .iter()
                        .map(|n| {
                            if n.object_type == "Thread" {
                                format!("T{}[{}]", n.thread_id.unwrap_or(0), n.object_status)
                            } else {
                                n.object_type.clone()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" -> ");
                    let prefix = if ch.is_deadlock_cycle {
                        "DEADLOCK "
                    } else {
                        ""
                    };
                    push_text(
                        ops,
                        right_x + 14,
                        cy,
                        right_w - 28,
                        16,
                        &truncate_str(&format!("{prefix}{path_txt}"), 72),
                        if ch.is_deadlock_cycle {
                            pal.signal_red
                        } else {
                            pal.accent_focus
                        },
                        ch.is_deadlock_cycle,
                        true,
                        FontTier::Small,
                        false,
                    );
                    cy += 18;
                }
                cy += 4;
            }

            ops.push(DrawOp::Line {
                x1: right_x + 12,
                y1: cy,
                x2: right_x + right_w - 12,
                y2: cy,
                color: pal.border_subtle,
            });
            cy += 6;
            push_text(
                ops,
                right_x + 14,
                cy,
                right_w - 28,
                16,
                "TID       State        Wait Reason             Prio    CtxSw",
                pal.ink_muted,
                false,
                true,
                FontTier::Small,
                false,
            );
            cy += 20;
            let vis_t = ((body_y + body_h - cy - 8) / 20).max(1) as usize;
            let start = self
                .wait_thread_scroll
                .min(d.threads.len().saturating_sub(1));
            for th in d.threads.iter().skip(start).take(vis_t) {
                let line = format!(
                    "{:<8}  {:<11}  {:<22}  {:>4}  {:>7}",
                    th.tid,
                    truncate_str(&th.state, 11),
                    truncate_str(&th.wait_reason, 22),
                    th.priority,
                    th.context_switches
                );
                push_text(
                    ops,
                    right_x + 14,
                    cy,
                    right_w - 28,
                    18,
                    &line,
                    if th.state == "Running" {
                        pal.signal_ok
                    } else if th.wait_reason.contains("Suspended") {
                        pal.signal_red
                    } else {
                        pal.ink_secondary
                    },
                    false,
                    true,
                    FontTier::Small,
                    false,
                );
                cy += 20;
            }
        } else {
            let empty_lbl = match self.prefs.locale {
                Locale::Vi => "Chọn một tiến trình bên trái để soi toàn bộ luồng & vòng đợi WCT.",
                Locale::En => {
                    "Select a process on the left to inspect all threads & WCT wait chains."
                }
            };
            push_text(
                ops,
                right_x + 16,
                body_y + 24,
                right_w - 32,
                20,
                empty_lbl,
                pal.ink_muted,
                false,
                false,
                FontTier::Body,
                false,
            );
        }
    }
}
