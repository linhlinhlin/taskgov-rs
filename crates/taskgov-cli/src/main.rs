//! `wtm`: CLI, TUI, 24/7 Service IPC, Local MCP Server & Benchmark tool for TaskGov-RS.

#![forbid(unsafe_code)]

mod bench;
mod cli_args;
mod commands;
mod commands_govern;
mod format;
mod gui;
mod mcp;
mod mcp_transport;
mod service_host;
mod service_ipc;
mod service_ipc_client;
mod service_ipc_ext;
mod tui;
mod uninstall;
mod web;

use clap::Parser;

use crate::cli_args::Cli;

fn main() {
    let cli = Cli::parse();
    if let Err(err) = commands::dispatch(cli.command) {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}
