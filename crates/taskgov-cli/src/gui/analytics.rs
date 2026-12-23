//! Deep real-time Statistics (`Thống kê` / `Analytics`) view and Per-Logical-Core CPU bar strip
//! for `wtm gui` (`#![forbid(unsafe_code)]`).
//!
//! Computes live memory composition, Top-5 grouped CPU & RAM applications with real Windows app
//! icons, Conformal latency `p50`/`p95`/`p99` session percentiles, system uptime, and governor
//! intervention statistics with whisper-quiet flat Linear/Fluent 2 tonal cards.

use std::collections::BTreeMap;

use taskgov_policy::{DecisionOutcome, GovernorAction};
use taskgov_sys::{DrawOp, FontTier};

use super::charts::push_text;
use super::grouping::{classify_category, ProcCategory};
use super::i18n::{strings, Locale};
use super::GuiApp;
use crate::format::{fmt_mib, truncate_str};

struct AppRankItem {
    friendly_name: String,
    image_path: String,
    count: usize,
    cpu: f32,
    rss: u64,
}

pub(super) fn format_uptime(secs: u64, locale: Locale) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    match locale {
        Locale::Vi => {
            if days > 0 {
                format!("{days} ngày {hours}g {mins}p")
            } else if hours > 0 {
                format!("{hours}g {mins:02}p")
            } else {
                format!("{mins} phút")
            }
        }
        Locale::En => {
            if days > 0 {
                format!("{days}d {hours}h {mins}m")
            } else if hours > 0 {
                format!("{hours}h {mins:02}m")
            } else {
                format!("{mins}m")
            }
        }
    }
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p.clamp(0.0, 1.0)).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

impl GuiApp {
    /// Renders the sleek Per-Logical-Core live CPU% bar strip at the top of `Performance` view.
    pub(super) fn draw_per_core_strip(
        &self,
        ops: &mut Vec<DrawOp>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        let pal = self.palette();
        let t = strings(self.prefs.locale);
        let cores = &self.snapshot.per_core_cpu_percent;
        let total_cores = cores.len().max(1);
        let count = cores.len().clamp(1, 32);

        ops.push(DrawOp::RoundRect {
            x,
            y,
            w,
            h,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        push_text(
            ops,
            x + 16,
            y + 8,
            (w - 282).max(120),
            18,
            t.perf_per_core_title,
            pal.ink_secondary,
            true,
            false,
            FontTier::Small,
            false,
        );
        let peak_core = cores.iter().copied().fold(0.0f32, f32::max);
        let peak_lbl = match self.prefs.locale {
            Locale::Vi => format!("Đỉnh lõi: {peak_core:.0}%  •  {total_cores} luồng"),
            Locale::En => format!("Peak core: {peak_core:.0}%  •  {total_cores} logical"),
        };
        push_text(
            ops,
            x + w - 262,
            y + 8,
            246,
            18,
            &peak_lbl,
            if peak_core >= 85.0 {
                pal.signal_red
            } else {
                pal.ink_muted
            },
            false,
            true,
            FontTier::Small,
            true,
        );

        let bar_area_x = x + 16;
        let bar_area_w = (w - 32).max(120);
        let gap = if count > 16 { 4 } else { 8 };
        let cell_w = ((bar_area_w - gap * (count as i32 - 1)) / count as i32).max(14);
        let track_y = y + 30;
        let track_h = (h - 48).clamp(16, 36);

        for (i, &pct) in cores.iter().take(count).enumerate() {
            let cx = bar_area_x + (i as i32) * (cell_w + gap);
            let hot = pct >= 85.0;
            ops.push(DrawOp::RoundRect {
                x: cx,
                y: track_y,
                w: cell_w,
                h: track_h,
                radius: 4,
                fill: Some(pal.bg_canvas),
                stroke: None,
            });
            let fill_h = ((pct.clamp(0.0, 100.0) / 100.0) * track_h as f32).round() as i32;
            if fill_h > 0 {
                let fh = fill_h.max(3).min(track_h);
                ops.push(DrawOp::RoundRect {
                    x: cx,
                    y: track_y + track_h - fh,
                    w: cell_w,
                    h: fh,
                    radius: 3,
                    fill: Some(if hot {
                        pal.signal_red
                    } else {
                        pal.accent_focus
                    }),
                    stroke: None,
                });
            }
            if cell_w >= 28 {
                let lbl = format!("C{i} {:.0}%", pct);
                push_text(
                    ops,
                    cx,
                    track_y + track_h + 2,
                    cell_w,
                    14,
                    &lbl,
                    pal.ink_muted,
                    false,
                    true,
                    FontTier::Small,
                    false,
                );
            } else {
                push_text(
                    ops,
                    cx,
                    track_y + track_h + 2,
                    cell_w,
                    14,
                    &format!("{i}"),
                    pal.ink_muted,
                    false,
                    true,
                    FontTier::Small,
                    false,
                );
            }
        }
    }

    /// Renders the deep real-time `Thống kê` (`Analytics`) view.
    pub(super) fn draw_analytics_view(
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
        let decisions = self.decisions();

        let (avg_cpu, peak_cpu) = if hist.is_empty() {
            (s.total_cpu_percent as f64, s.total_cpu_percent as f64)
        } else {
            let sum: f64 = hist.iter().map(|h| h.total_cpu_percent as f64).sum();
            let peak = hist
                .iter()
                .map(|h| h.total_cpu_percent as f64)
                .fold(0.0f64, f64::max);
            (sum / hist.len() as f64, peak)
        };

        let mut q_vals: Vec<f64> = hist
            .iter()
            .filter_map(|h| h.conformal_latency.map(|c| c.conformal_upper_ms))
            .collect();
        q_vals.sort_by(|a, b| a.total_cmp(b));
        let lat_txt = if q_vals.is_empty() {
            "—".into()
        } else {
            format!(
                "{:.1} / {:.1} / {:.1} ms",
                percentile_sorted(&q_vals, 0.50),
                percentile_sorted(&q_vals, 0.95),
                percentile_sorted(&q_vals, 0.99),
            )
        };

        let applied_count = decisions
            .iter()
            .filter(|d| matches!(d.outcome, DecisionOutcome::Applied))
            .count();
        let trimmed_bytes: u64 = decisions
            .iter()
            .filter(|d| matches!(d.outcome, DecisionOutcome::Applied))
            .filter_map(|d| match d.action {
                GovernorAction::TrimWorkingSet { rss_bytes, .. } => Some(rss_bytes),
                _ => None,
            })
            .sum();
        let inter_txt = if trimmed_bytes > 0 {
            format!("{applied_count}  •  {}", fmt_mib(trimmed_bytes))
        } else {
            match self.prefs.locale {
                Locale::Vi => format!("{applied_count} đã áp dụng  ({} nhật ký)", decisions.len()),
                Locale::En => format!("{applied_count} applied  ({} logged)", decisions.len()),
            }
        };

        // 1. Borderless 4-column Session KPI strip.
        let kpis = [
            (
                t.analytics_uptime,
                format_uptime(self.snapshot.system_uptime_secs, self.prefs.locale),
                (w * 22) / 100,
            ),
            (
                t.analytics_cpu_stats,
                format!("{avg_cpu:.1}% / {peak_cpu:.1}%"),
                (w * 24) / 100,
            ),
            (t.analytics_latency_pct, lat_txt, (w * 28) / 100),
            (t.analytics_interventions, inter_txt, w - (w * 74) / 100),
        ];
        let mut kx = x;
        for (lbl, val, cw) in &kpis {
            push_text(
                ops,
                kx,
                y,
                cw - 14,
                16,
                lbl,
                pal.ink_muted,
                false,
                false,
                FontTier::Small,
                false,
            );
            push_text(
                ops,
                kx,
                y + 20,
                cw - 14,
                26,
                val,
                pal.ink_primary,
                true,
                true,
                FontTier::Body,
                false,
            );
            kx += *cw;
        }
        ops.push(DrawOp::Line {
            x1: x,
            y1: y + 54,
            x2: x + w,
            y2: y + 54,
            color: pal.border_subtle,
        });

        // 2. Physical Memory Composition Stacked Bar Card.
        let mem_y = y + 68;
        let mem_h = 98;
        ops.push(DrawOp::RoundRect {
            x,
            y: mem_y,
            w,
            h: mem_h,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        let total_phys = s.total_phys_bytes.max(1);
        let used_phys = s.used_phys_bytes.min(total_phys);
        // Partition physical used RAM into User Apps vs Background & System proportionally so
        // shared DLL double-counting never clamps the second segment to 0.0 GB.
        let mut app_ws: u64 = 0;
        let mut other_ws: u64 = 0;
        for p in &self.snapshot.processes {
            if classify_category(p) == ProcCategory::App {
                app_ws = app_ws.saturating_add(p.working_set_bytes);
            } else {
                other_ws = other_ws.saturating_add(p.working_set_bytes);
            }
        }
        let sum_ws = app_ws.saturating_add(other_ws);
        let app_phys = if sum_ws > used_phys && sum_ws > 0 {
            ((app_ws as f64 / sum_ws as f64) * used_phys as f64).round() as u64
        } else {
            app_ws.min(used_phys)
        };
        let sys_cache = used_phys.saturating_sub(app_phys);
        let free_phys = total_phys.saturating_sub(used_phys);

        push_text(
            ops,
            x + 18,
            mem_y + 12,
            260,
            20,
            t.analytics_mem_comp,
            pal.ink_primary,
            true,
            false,
            FontTier::Body,
            false,
        );
        let gb = |b: u64| b as f64 / (1024.0 * 1024.0 * 1024.0);
        let mem_right = format!(
            "{:.1} / {:.1} GB ({}%)",
            gb(used_phys),
            gb(total_phys),
            s.memory_load_percent
        );
        push_text(
            ops,
            x + w - 240,
            mem_y + 12,
            222,
            20,
            &mem_right,
            if s.memory_load_percent >= 85 {
                pal.signal_red
            } else {
                pal.ink_secondary
            },
            true,
            true,
            FontTier::Body,
            true,
        );

        let bar_x = x + 18;
        let bar_w = (w - 36).max(80);
        let bar_y = mem_y + 42;
        let active_w = ((app_phys as f64 / total_phys as f64) * bar_w as f64).round() as i32;
        let cache_w = ((sys_cache as f64 / total_phys as f64) * bar_w as f64).round() as i32;
        ops.push(DrawOp::RoundRect {
            x: bar_x,
            y: bar_y,
            w: bar_w,
            h: 12,
            radius: 6,
            fill: Some(pal.bg_canvas),
            stroke: None,
        });
        if active_w > 0 {
            ops.push(DrawOp::RoundRect {
                x: bar_x,
                y: bar_y,
                w: active_w.clamp(6, bar_w),
                h: 12,
                radius: 5,
                fill: Some(pal.accent_focus),
                stroke: None,
            });
        }
        if cache_w > 0 && active_w < bar_w {
            let avail_w = bar_w - active_w;
            let sx = bar_x + active_w;
            let sw = cache_w.min(avail_w).max(avail_w.min(3));
            ops.push(DrawOp::RoundRect {
                x: sx,
                y: bar_y,
                w: sw,
                h: 12,
                radius: 3,
                fill: Some(pal.border_strong),
                stroke: None,
            });
        }

        let legend_y = mem_y + 66;
        let leg_items = [
            (
                pal.accent_focus,
                format!("{}  {:.1} GB", t.analytics_mem_active, gb(app_phys)),
            ),
            (
                pal.border_strong,
                format!("{}  {:.1} GB", t.analytics_mem_standby, gb(sys_cache)),
            ),
            (
                pal.border_hair,
                format!("{}  {:.1} GB", t.analytics_mem_free, gb(free_phys)),
            ),
        ];
        let leg_col_w = bar_w / 3;
        for (idx, (col, text)) in leg_items.iter().enumerate() {
            let lx = bar_x + (idx as i32) * leg_col_w;
            ops.push(DrawOp::Circle {
                cx: lx + 4,
                cy: legend_y + 8,
                r: 4,
                fill: Some(*col),
                stroke: None,
            });
            push_text(
                ops,
                lx + 14,
                legend_y,
                leg_col_w - 18,
                18,
                text,
                pal.ink_secondary,
                false,
                true,
                FontTier::Small,
                false,
            );
        }

        // 3. Top-5 Grouped CPU & Memory Applications Breakdown (deterministic BTreeMap + total sort).
        let mut grouped: BTreeMap<String, AppRankItem> = BTreeMap::new();
        for p in &self.snapshot.processes {
            let key = p.name.to_ascii_lowercase();
            let path = self.meta_cache.cached_path(p).unwrap_or("");
            let entry = grouped.entry(key).or_insert_with(|| AppRankItem {
                friendly_name: self
                    .meta_cache
                    .friendly_name(&p.name, if path.is_empty() { None } else { Some(path) }),
                image_path: path.to_string(),
                count: 0,
                cpu: 0.0,
                rss: 0,
            });
            entry.count += 1;
            entry.cpu += p.cpu_percent;
            entry.rss = entry.rss.saturating_add(p.working_set_bytes);
            if entry.image_path.is_empty() && !path.is_empty() {
                entry.image_path = path.to_string();
            }
        }
        let all_apps: Vec<AppRankItem> = grouped.into_values().collect();

        let mut by_cpu: Vec<&AppRankItem> = all_apps.iter().collect();
        by_cpu.sort_by(|a, b| {
            b.cpu
                .total_cmp(&a.cpu)
                .then_with(|| b.rss.cmp(&a.rss))
                .then_with(|| a.friendly_name.cmp(&b.friendly_name))
        });
        let mut by_mem: Vec<&AppRankItem> = all_apps.iter().collect();
        by_mem.sort_by(|a, b| {
            b.rss
                .cmp(&a.rss)
                .then_with(|| b.cpu.total_cmp(&a.cpu))
                .then_with(|| a.friendly_name.cmp(&b.friendly_name))
        });

        let cards_y = mem_y + mem_h + 14;
        let cards_h = (h - (cards_y - y)).max(210);
        let gap = 14;
        let col_w = (w - gap) / 2;

        self.draw_top_apps_card(
            ops,
            x,
            cards_y,
            col_w,
            cards_h,
            t.analytics_top_cpu,
            &by_cpu,
            true,
        );
        self.draw_top_apps_card(
            ops,
            x + col_w + gap,
            cards_y,
            w - col_w - gap,
            cards_h,
            t.analytics_top_mem,
            &by_mem,
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_top_apps_card(
        &self,
        ops: &mut Vec<DrawOp>,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        title: &str,
        items: &[&AppRankItem],
        is_cpu: bool,
    ) {
        let pal = self.palette();
        ops.push(DrawOp::RoundRect {
            x,
            y,
            w,
            h,
            radius: 10,
            fill: Some(pal.bg_surface),
            stroke: Some(pal.border_subtle),
        });
        push_text(
            ops,
            x + 18,
            y + 14,
            w - 36,
            20,
            title,
            pal.ink_primary,
            true,
            false,
            FontTier::Body,
            false,
        );

        let top_val = items
            .first()
            .map(|a| {
                if is_cpu {
                    a.cpu.max(1.0) as f64
                } else {
                    a.rss.max(1) as f64
                }
            })
            .unwrap_or(1.0);
        let row_h = ((h - 52) / 5).clamp(32, 46);

        for (idx, item) in items.iter().take(5).enumerate() {
            let ry = y + 44 + (idx as i32) * row_h;
            ops.push(DrawOp::AppIcon {
                x: x + 18,
                y: ry + 4,
                size: 16,
                path: item.image_path.clone(),
                fallback_color: pal.ink_muted,
            });
            let name_txt = if item.count > 1 {
                format!("{} ({})", truncate_str(&item.friendly_name, 22), item.count)
            } else {
                truncate_str(&item.friendly_name, 26)
            };
            push_text(
                ops,
                x + 42,
                ry + 2,
                w - 148,
                18,
                &name_txt,
                pal.ink_primary,
                false,
                false,
                FontTier::Small,
                false,
            );
            let val_txt = if is_cpu {
                format!("{:.1}%", item.cpu)
            } else {
                fmt_mib(item.rss)
            };
            let is_hot = is_cpu && item.cpu >= 25.0;
            push_text(
                ops,
                x + w - 102,
                ry + 2,
                84,
                18,
                &val_txt,
                if is_hot {
                    pal.signal_red
                } else {
                    pal.ink_secondary
                },
                true,
                true,
                FontTier::Small,
                true,
            );

            let bar_w = (w - 60).max(40);
            let cur = if is_cpu {
                item.cpu as f64
            } else {
                item.rss as f64
            };
            let frac = (cur / top_val).clamp(0.03, 1.0);
            let fw = (frac * bar_w as f64).round() as i32;
            ops.push(DrawOp::RoundRect {
                x: x + 42,
                y: ry + 23,
                w: bar_w,
                h: 4,
                radius: 2,
                fill: Some(pal.bg_canvas),
                stroke: None,
            });
            ops.push(DrawOp::RoundRect {
                x: x + 42,
                y: ry + 23,
                w: fw.max(4).min(bar_w),
                h: 4,
                radius: 2,
                fill: Some(if is_hot {
                    pal.signal_red
                } else if idx == 0 {
                    pal.accent_focus
                } else {
                    pal.border_strong
                }),
                stroke: None,
            });
        }
    }
}
