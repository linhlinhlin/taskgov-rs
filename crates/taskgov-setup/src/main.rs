//! Native zero-checkbox Windows 11 fast installer & zero-console service supervisor
//! for TaskGov (`TaskGovSetup.exe`).
//!
//! Operates in three modes from one compact native Win32 binary (zero VBScript, zero WebView):
//! 1. Default: Frameless rounded Windows 11 silent installer with smooth monotonic progress.
//! 2. `--supervise`: Zero-console background service supervisor with Win32 Job Object lifecycle
//!    and exponential-backoff crash recovery.
//! 3. `--launch-gui`: Zero-console desktop shortcut launcher opening `wtm.exe gui`.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod brand_gdip;
#[forbid(unsafe_code)]
mod i18n;
#[forbid(unsafe_code)]
mod installer;
#[forbid(unsafe_code)]
mod ps_helpers;
#[forbid(unsafe_code)]
mod scripts;
mod win_gui;
mod win_ipc;
mod win_paint;

fn main() {
    let args = installer::SetupArgs::parse_from_env();
    if args.verify_embedded {
        std::process::exit(installer::verify_embedded_payload());
    }
    if args.supervise {
        std::process::exit(installer::run_service_supervisor(&args));
    }
    if args.launch_gui {
        std::process::exit(installer::run_gui_launcher(&args));
    }
    win_gui::run_setup_window(args);
}
