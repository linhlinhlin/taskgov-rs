//! Event-driven Win32 window loop and headless/screenshot driver for `wtm gui`
//! (`#![forbid(unsafe_code)]`).

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use taskgov_sys::{current_gdi_object_count, install_ctrl_c_flag, GuiEvent, NativeWindow};

use super::state::mark_onboarding_complete;
use super::theme::{GuiOverlay, GuiView, WelcomeStage};
use super::{GuiApp, GuiOptions};

/// Runs the lightweight native Win32 desktop console (`wtm gui`).
pub fn run_gui(opts: GuiOptions) -> Result<(), Box<dyn std::error::Error>> {
    let mut app = GuiApp::new(&opts)?;
    let visible = opts.headless_ticks == 0 && opts.screenshot.is_none();
    let mut win = NativeWindow::create("TaskGov", 1160, 740, false)?;
    let pal0 = app.palette();
    win.set_theme_chrome(pal0.is_dark, pal0.bg_canvas);
    app.theme_dirty = false;
    let tick_rate = Duration::from_millis(opts.interval_ms.max(100));

    if visible {
        win.show();
    }
    let _ = win.poll_events();
    let (w0, h0) = win.client_size();
    let mut ops = Vec::with_capacity(512);
    let mut hits = Vec::with_capacity(64);
    app.build_frame_into(w0, h0, &mut ops, &mut hits);
    win.render_ops(&ops)?;

    if opts.headless_ticks > 0 || opts.screenshot.is_some() {
        let ticks = opts
            .headless_ticks
            .max(if opts.screenshot.is_some() { 3 } else { 0 });
        let gdi_start = current_gdi_object_count();
        for _ in 0..ticks {
            std::thread::sleep(tick_rate);
            let _ = win.poll_events();
            let _ = app.refresh();
            app.motion.step(2.0);
            let (w, h) = win.client_size();
            app.build_frame_into(w, h, &mut ops, &mut hits);
            win.render_ops(&ops)?;
        }
        if let Some(path) = &opts.screenshot {
            let (w, h) = win.client_size();
            app.build_frame_into(w, h, &mut ops, &mut hits);
            win.render_ops_to_bmp(&ops, path)?;
        }
        let gdi_end = current_gdi_object_count();
        println!(
            "GUI_HEADLESS_OK mode={} theme={} lang={} ticks={} procs={} ui_rss_mib={:.2} ui_handles={} gdi_start={} gdi_end={}",
            if app.is_service_client() {
                "service_ipc"
            } else {
                "standalone"
            },
            app.prefs.theme.as_str(),
            app.prefs.locale.code(),
            ticks,
            app.snapshot.processes.len(),
            app.ui_rss_bytes as f64 / (1024.0 * 1024.0),
            app.ui_handles,
            gdi_start,
            gdi_end
        );
        return Ok(());
    }

    let ctrl_c = install_ctrl_c_flag();
    let mut last_tick = Instant::now();
    let mut last_frame = Instant::now();
    let mut pending_events: VecDeque<GuiEvent> = VecDeque::new();
    loop {
        if ctrl_c.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut should_redraw = false;
        pending_events.extend(win.poll_events());
        while let Some(ev) = pending_events.pop_front() {
            let mut break_to_rebuild_hits = false;
            match ev {
                GuiEvent::CloseRequested => return Ok(()),
                GuiEvent::CommandPalette => {
                    if app.overlay.is_palette() {
                        app.close_command_palette();
                    } else {
                        app.open_command_palette();
                    }
                    should_redraw = true;
                    break_to_rebuild_hits = true;
                }
                GuiEvent::TextChar(ch) => {
                    if app.overlay.is_palette() {
                        if app.palette_query.chars().count() < 48 {
                            app.palette_query.push(ch);
                            app.palette_selected = 0;
                            should_redraw = true;
                            break_to_rebuild_hits = true;
                        }
                    } else if app.search_focused && !app.overlay.is_welcome() {
                        if app.search_query.chars().count() < 48 {
                            app.search_query.push(ch);
                            app.proc_scroll = 0;
                            should_redraw = true;
                            break_to_rebuild_hits = true;
                        }
                    } else if ch == '/' && !app.overlay.is_welcome() {
                        if app.active_view != GuiView::Processes {
                            app.select_view(GuiView::Processes);
                        }
                        app.search_focused = true;
                        should_redraw = true;
                        break_to_rebuild_hits = true;
                    }
                }
                GuiEvent::Backspace if app.overlay.is_palette() => {
                    if app.palette_query.pop().is_some() {
                        app.palette_selected = 0;
                        should_redraw = true;
                        break_to_rebuild_hits = true;
                    }
                }
                GuiEvent::Backspace if app.search_focused => {
                    if app.search_query.pop().is_some() {
                        app.proc_scroll = 0;
                        should_redraw = true;
                        break_to_rebuild_hits = true;
                    }
                }
                GuiEvent::Backspace => {}
                GuiEvent::Escape => {
                    if app.overlay.is_palette() {
                        app.close_command_palette();
                        should_redraw = true;
                        break_to_rebuild_hits = true;
                    } else if app.search_focused || !app.search_query.is_empty() {
                        app.search_query.clear();
                        app.search_focused = false;
                        app.proc_scroll = 0;
                        should_redraw = true;
                        break_to_rebuild_hits = true;
                    } else {
                        match app.overlay {
                            GuiOverlay::Welcome(_) => {
                                mark_onboarding_complete();
                                app.overlay = GuiOverlay::None;
                                should_redraw = true;
                                break_to_rebuild_hits = true;
                            }
                            GuiOverlay::Inspector(_) => {
                                app.overlay = GuiOverlay::None;
                                app.terminate_confirm = None;
                                should_redraw = true;
                                break_to_rebuild_hits = true;
                            }
                            GuiOverlay::CommandPalette => {
                                app.close_command_palette();
                                should_redraw = true;
                                break_to_rebuild_hits = true;
                            }
                            GuiOverlay::None => return Ok(()),
                        }
                    }
                }
                GuiEvent::KeyChar('\n') => {
                    if app.overlay.is_palette() {
                        let idx = app.palette_selected;
                        app.execute_palette_index(idx);
                        should_redraw = true;
                        break_to_rebuild_hits = true;
                    } else if app.search_focused {
                        app.search_focused = false;
                        should_redraw = true;
                    } else {
                        match app.overlay {
                            GuiOverlay::Welcome(WelcomeStage::Intro) => {
                                app.overlay = GuiOverlay::Welcome(WelcomeStage::Setup);
                                app.motion.welcome_slide.set_target(1.0);
                                should_redraw = true;
                                break_to_rebuild_hits = true;
                            }
                            GuiOverlay::Welcome(WelcomeStage::Setup) => {
                                mark_onboarding_complete();
                                app.overlay = GuiOverlay::None;
                                should_redraw = true;
                                break_to_rebuild_hits = true;
                            }
                            GuiOverlay::None if app.active_view == GuiView::Processes => {
                                if let Some(row) = app.display_rows().get(app.proc_scroll) {
                                    if row.is_group {
                                        if !app.expanded_groups.remove(&row.group_key) {
                                            app.expanded_groups.insert(row.group_key.clone());
                                        }
                                    } else {
                                        app.open_inspector_for_identity(row.identity);
                                    }
                                    should_redraw = true;
                                    break_to_rebuild_hits = true;
                                }
                            }
                            GuiOverlay::Inspector(_) => {
                                app.overlay = GuiOverlay::None;
                                app.terminate_confirm = None;
                                should_redraw = true;
                                break_to_rebuild_hits = true;
                            }
                            _ => {}
                        }
                    }
                }
                GuiEvent::KeyChar(_) if app.search_focused || app.overlay.is_palette() => {}
                GuiEvent::KeyChar('q') => return Ok(()),
                GuiEvent::KeyChar('t') => {
                    app.toggle_theme();
                    should_redraw = true;
                }
                GuiEvent::KeyChar('l') => {
                    app.toggle_locale();
                    should_redraw = true;
                }
                GuiEvent::KeyChar(d @ '1'..='9') if !app.overlay.is_welcome() => {
                    let idx = (d as u8 - b'1') as usize;
                    if let Some(&v) = GuiView::ALL.get(idx) {
                        app.select_view(v);
                        should_redraw = true;
                        break_to_rebuild_hits = true;
                    }
                }
                GuiEvent::KeyChar('e') if !app.overlay.is_welcome() => {
                    app.toggle_mode();
                    should_redraw = true;
                    break_to_rebuild_hits = true;
                }
                GuiEvent::KeyChar('x') if !app.overlay.is_welcome() => {
                    app.restore_all();
                    should_redraw = true;
                    break_to_rebuild_hits = true;
                }
                GuiEvent::KeyChar(' ') if !app.overlay.is_welcome() => {
                    app.paused = !app.paused;
                    should_redraw = true;
                }
                GuiEvent::Up if app.overlay.is_palette() => {
                    let len = app.palette_entries().len();
                    if len > 0 {
                        let cur = app.palette_selected.min(len - 1);
                        app.palette_selected = if cur == 0 { len - 1 } else { cur - 1 };
                        should_redraw = true;
                        break_to_rebuild_hits = true;
                    }
                }
                GuiEvent::Down if app.overlay.is_palette() => {
                    let len = app.palette_entries().len();
                    if len > 0 {
                        let cur = app.palette_selected.min(len - 1);
                        app.palette_selected = (cur + 1) % len;
                        should_redraw = true;
                        break_to_rebuild_hits = true;
                    }
                }
                GuiEvent::Up if !app.overlay.is_welcome() => {
                    app.scroll_active_list(-1);
                    should_redraw = true;
                    break_to_rebuild_hits = true;
                }
                GuiEvent::Down if !app.overlay.is_welcome() => {
                    app.scroll_active_list(1);
                    should_redraw = true;
                    break_to_rebuild_hits = true;
                }
                GuiEvent::Wheel { delta }
                    if delta != 0 && !app.overlay.is_welcome() && !app.overlay.is_palette() =>
                {
                    app.scroll_active_list(if delta > 0 { -2 } else { 2 });
                    should_redraw = true;
                    break_to_rebuild_hits = true;
                }
                GuiEvent::Up | GuiEvent::Down | GuiEvent::Wheel { .. } => {}
                GuiEvent::Hover { x, y } => {
                    if app.handle_hover(x, y, &hits) {
                        should_redraw = true;
                    }
                    win.set_hand_cursor(app.hovered_target.is_some());
                }
                GuiEvent::HoverLeave => {
                    if app.cursor_pos.take().is_some() || app.hovered_target.take().is_some() {
                        app.motion.hover_blend.snap(0.0);
                        should_redraw = true;
                    }
                    win.set_hand_cursor(false);
                }
                GuiEvent::Click { x, y } => {
                    if app.handle_click(x, y, &hits) {
                        should_redraw = true;
                        break_to_rebuild_hits = true;
                    }
                }
                GuiEvent::KeyChar('r') | GuiEvent::Repaint => {
                    if ev == GuiEvent::KeyChar('r') {
                        let _ = app.refresh();
                    }
                    should_redraw = true;
                    break_to_rebuild_hits = true;
                }
                GuiEvent::KeyChar(_) => {}
            }
            if break_to_rebuild_hits {
                break;
            }
        }

        if let Some(exp) = app.toast_expires_at {
            if Instant::now() >= exp {
                app.toast.clear();
                app.toast_expires_at = None;
                should_redraw = true;
            }
        }

        if app.theme_dirty {
            let pal = app.palette();
            win.set_theme_chrome(pal.is_dark, pal.bg_canvas);
            app.theme_dirty = false;
            should_redraw = true;
        }

        if !app.paused && last_tick.elapsed() >= tick_rate {
            if app.refresh() {
                should_redraw = true;
            }
            last_tick = Instant::now();
        }

        let dt = last_frame.elapsed().as_secs_f64().clamp(0.001, 0.1);
        last_frame = Instant::now();
        if app.motion.is_active() {
            app.motion.step(dt);
            should_redraw = true;
        }

        if should_redraw {
            let (w, h) = win.client_size();
            app.build_frame_into(w, h, &mut ops, &mut hits);
            if let Some((mx, my)) = app.cursor_pos {
                let live_hover = super::input::hover_hit_target(&hits, mx, my);
                app.hovered_target = live_hover;
                win.set_hand_cursor(live_hover.is_some());
            }
            win.render_ops(&ops)?;
        }

        // Immediately dispatch remaining queued input events after refreshing `hits`.
        if !pending_events.is_empty() {
            continue;
        }
        // Event-driven sleep: 60 Hz strictly while springs are moving, quiet 33ms idle otherwise.
        let sleep_ms = if app.motion.is_active() { 16 } else { 33 };
        std::thread::sleep(Duration::from_millis(sleep_ms));
    }
}
