//! Layer 2 Deterministic Engineering Gate: Workspace Architecture & Module Boundary Enforcer.
//!
//! Parses every `crates/*/Cargo.toml` and verifies the strict acyclic dependency DAG,
//! `#![forbid(unsafe_code)]` isolation, and zero direct Win32 mutations inside pure policy modules.

#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

#[test]
fn workspace_crate_dependency_dag_and_unsafe_isolation_hold() {
    let root = workspace_root();

    let sys_toml = fs::read_to_string(root.join("crates/taskgov-sys/Cargo.toml")).unwrap();
    for forbidden in ["taskgov-core", "taskgov-policy", "taskgov-cli"] {
        assert!(
            !sys_toml.contains(forbidden),
            "taskgov-sys must not depend on `{forbidden}`"
        );
    }

    let core_toml = fs::read_to_string(root.join("crates/taskgov-core/Cargo.toml")).unwrap();
    for forbidden in ["taskgov-policy", "taskgov-cli"] {
        assert!(
            !core_toml.contains(forbidden),
            "taskgov-core must not depend on `{forbidden}`"
        );
    }
    assert!(
        core_toml.contains("workspace = true"),
        "taskgov-core must inherit workspace lints"
    );

    let policy_toml = fs::read_to_string(root.join("crates/taskgov-policy/Cargo.toml")).unwrap();
    assert!(
        !policy_toml.contains("taskgov-cli"),
        "taskgov-policy must not depend on `taskgov-cli`"
    );
    assert!(
        policy_toml.contains("workspace = true"),
        "taskgov-policy must inherit workspace lints"
    );

    let cli_toml = fs::read_to_string(root.join("crates/taskgov-cli/Cargo.toml")).unwrap();
    assert!(
        cli_toml.contains("workspace = true"),
        "taskgov-cli must inherit workspace lints"
    );

    // Verify pure policy modules never invoke Win32 actuators.
    for pure_rel in [
        "crates/taskgov-policy/src/engine.rs",
        "crates/taskgov-policy/src/engine_subsystems.rs",
        "crates/taskgov-policy/src/engine_types.rs",
        "crates/taskgov-policy/src/fsm.rs",
        "crates/taskgov-policy/src/config.rs",
    ] {
        let src = fs::read_to_string(root.join(pure_rel)).unwrap();
        for win32_call in [
            "set_process_priority",
            "set_process_default_cpu_sets",
            "apply_verified_controls",
            "trim_process_working_set",
            "set_active_power_scheme",
            "OpenProcess",
        ] {
            assert!(
                !src.contains(win32_call),
                "pure policy module `{pure_rel}` must not call Win32 actuator `{win32_call}`"
            );
        }
    }

    // Verify `#![forbid(unsafe_code)]` is explicitly present in every non-sys crate root.
    for safe_root in [
        "crates/taskgov-core/src/lib.rs",
        "crates/taskgov-policy/src/lib.rs",
        "crates/taskgov-cli/src/main.rs",
    ] {
        let src = fs::read_to_string(root.join(safe_root)).unwrap();
        assert!(
            src.contains("#![forbid(unsafe_code)]"),
            "`{safe_root}` must declare `#![forbid(unsafe_code)]`"
        );
    }

    // Verify `taskgov-setup` keeps installer & PowerShell helpers safe and avoids core/policy bloat.
    let setup_toml = fs::read_to_string(root.join("crates/taskgov-setup/Cargo.toml")).unwrap();
    for forbidden in [
        "taskgov-core",
        "taskgov-policy",
        "taskgov-cli",
        "serde",
        "clap",
    ] {
        assert!(
            !setup_toml.contains(forbidden),
            "taskgov-setup must stay lean and not depend on `{forbidden}`"
        );
    }
    let setup_main = fs::read_to_string(root.join("crates/taskgov-setup/src/main.rs"))
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        setup_main.contains("#[forbid(unsafe_code)]\nmod i18n;")
            && setup_main.contains("#[forbid(unsafe_code)]\nmod installer;")
            && setup_main.contains("#[forbid(unsafe_code)]\nmod ps_helpers;")
            && setup_main.contains("#[forbid(unsafe_code)]\nmod scripts;"),
        "taskgov-setup/src/main.rs must enforce #[forbid(unsafe_code)] on i18n, installer, ps_helpers, and scripts"
    );

    // Anti-God-file LOC gate: every `.rs` source file across all crates must remain <= 750 LOC.
    let mut violations = Vec::new();
    check_rs_loc_recursive(&root.join("crates"), 750, &mut violations);
    assert!(
        violations.is_empty(),
        "Anti-God-file LOC gate violated (>750 LOC): {:?}",
        violations
    );
}

#[test]
fn web_assets_enforce_modularity_zero_xss_sinks_and_wire_contract_parity() {
    let root = workspace_root();
    let web_dir = root.join("crates/taskgov-cli/src/web");
    assert!(
        !web_dir.join("dashboard.html").exists(),
        "obsolete single-file dashboard.html God-file must stay removed"
    );

    let assets_dir = web_dir.join("assets");
    assert!(assets_dir.is_dir(), "web/assets directory must exist");

    let mut loc_violations = Vec::new();
    let mut all_js = String::new();
    let entries = fs::read_dir(&assets_dir).unwrap();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "html" | "css" | "js" | "mjs") {
            continue;
        }
        let content = fs::read_to_string(&path).unwrap();
        let lines = content.lines().count();
        if lines > 750 {
            loc_violations.push(format!("{} ({lines} LOC)", path.display()));
        }
        if ext == "js" || ext == "mjs" {
            for sink in [
                "innerHTML",
                "outerHTML",
                "insertAdjacentHTML",
                "document.write",
                "eval(",
                "new Function",
                ".slice().sort(",
            ] {
                assert!(
                    !content.contains(sink),
                    "forbidden DOM XSS sink or legacy sort `{sink}` found in {}",
                    path.display()
                );
            }
            if ext == "js" {
                all_js.push_str(&content);
                all_js.push('\n');
            }
        }
    }
    assert!(
        loc_violations.is_empty(),
        "Web asset Anti-God-file LOC gate violated (>750 LOC): {:?}",
        loc_violations
    );

    let index_html = fs::read_to_string(assets_dir.join("index.html")).unwrap();
    assert!(
        !index_html.contains("<script>") && !index_html.contains("<style>"),
        "index.html must contain ZERO inline <script> or <style> blocks under strict CSP"
    );
    assert!(
        !index_html.contains("style=\""),
        "index.html must contain ZERO inline style attributes under strict style-src 'self'"
    );
    assert!(
        index_html.contains(r#"id="cmd-dialog""#) && index_html.contains(r#"closedby="any""#),
        "index.html must expose native <dialog closedby=\"any\"> Command Palette"
    );

    // Layer 3 Rust <-> Web wire contract field parity check.
    let rust_wire_sources = [
        fs::read_to_string(root.join("crates/taskgov-core/src/model.rs")).unwrap(),
        fs::read_to_string(root.join("crates/taskgov-core/src/conformal.rs")).unwrap(),
        fs::read_to_string(root.join("crates/taskgov-core/src/wct_graph.rs")).unwrap(),
        fs::read_to_string(root.join("crates/taskgov-policy/src/manual.rs")).unwrap(),
        fs::read_to_string(root.join("crates/taskgov-cli/src/web/mod.rs")).unwrap(),
    ]
    .join("\n");

    for field in [
        "total_cpu_percent",
        "memory_load_percent",
        "conformal_upper_ms",
        "budget_ms",
        "working_set_bytes",
        "creation_time_100ns",
        "per_core_cpu_percent",
        "thread_states",
        "wait_chains",
        "affinity_mask_hex",
        "impact_hint",
        "service_name",
        "manually_restrained",
        "deadlock_cycle_pids",
    ] {
        assert!(
            rust_wire_sources.contains(field),
            "Rust DTO sources missing wire-contract field `{field}`"
        );
        assert!(
            all_js.contains(field),
            "Web Console JS modules missing wire-contract field `{field}`"
        );
    }
}

fn check_rs_loc_recursive(dir: &std::path::Path, max_lines: usize, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            check_rs_loc_recursive(&path, max_lines, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let content = fs::read_to_string(&path).unwrap_or_default();
            let count = content.lines().count();
            if count > max_lines {
                out.push(format!("{} ({count} LOC)", path.display()));
            }
        }
    }
}
