//! Unit tests for `wtm tui` identity-locked selection and 5-dimension telemetry rendering.

use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use taskgov_core::ProcessIdentity;
use taskgov_sys::DEFAULT_PIPE_NAME;

use super::{TuiApp, TuiOptions, TuiSort};

#[test]
fn b9_sort_and_filter_keep_highlighted_row_locked_to_selected_identity() {
    let mut app = TuiApp::new(&TuiOptions {
        config: None,
        enforce: false,
        interval_ms: 1000,
        no_gpu: true,
        pipe: DEFAULT_PIPE_NAME.to_string(),
        standalone: true,
        headless_ticks: 0,
    })
    .expect("init TuiApp");

    let id_a = ProcessIdentity {
        pid: 9001,
        creation_time_100ns: 100,
    };
    let id_b = ProcessIdentity {
        pid: 9002,
        creation_time_100ns: 200,
    };
    let mut proc_a = app.snapshot.processes[0].clone();
    proc_a.identity = id_a;
    proc_a.name = "alpha_cpu.exe".into();
    proc_a.cpu_percent = 90.0;
    proc_a.working_set_bytes = 10 * 1024 * 1024;

    let mut proc_b = proc_a.clone();
    proc_b.identity = id_b;
    proc_b.name = "beta_mem.exe".into();
    proc_b.cpu_percent = 5.0;
    proc_b.working_set_bytes = 500 * 1024 * 1024;

    app.snapshot.processes = vec![proc_a, proc_b];
    app.sort_by = TuiSort::Cpu;
    app.selected_identity = None;
    app.proc_table_state.select(Some(0));
    app.reconcile_selection_after_refresh();
    assert_eq!(app.selected_identity, Some(id_a));
    assert_eq!(app.proc_table_state.selected(), Some(0));

    app.handle_key(KeyCode::Char('m'), KeyModifiers::NONE);
    let list = app.filtered_sorted_processes();
    let row = app.proc_table_state.selected().expect("selected row");
    assert_eq!(list[row].identity, id_a);
    assert_eq!(
        app.selected_process().expect("selected proc").identity,
        id_a
    );

    app.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
    for ch in "beta".chars() {
        app.handle_key(KeyCode::Char(ch), KeyModifiers::NONE);
    }
    let filtered = app.filtered_sorted_processes();
    let frow = app.proc_table_state.selected().expect("filtered row");
    assert_eq!(filtered[frow].identity, id_b);
    assert_eq!(
        app.selected_process().expect("filtered proc").identity,
        id_b
    );
}

#[test]
fn tui_renders_all_five_telemetry_dimension_sparklines() {
    let mut app = TuiApp::new(&TuiOptions {
        config: None,
        enforce: false,
        interval_ms: 1000,
        no_gpu: true,
        pipe: DEFAULT_PIPE_NAME.to_string(),
        standalone: true,
        headless_ticks: 0,
    })
    .expect("init TuiApp");
    let mut terminal = Terminal::new(TestBackend::new(160, 40)).expect("test backend");
    terminal
        .draw(|frame| app.render(frame))
        .expect("render 5-dim TUI frame");

    let buf = terminal.backend().buffer();
    let mut rendered = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            rendered.push_str(buf[(x, y)].symbol());
        }
        rendered.push('\n');
    }
    for title in ["01 CPU", "02 RAM", "03 GPU", "04 DISK I/O", "05 NETWORK"] {
        assert!(
            rendered.contains(title),
            "expected 5-dim telemetry card `{title}` in TUI render"
        );
    }
}
