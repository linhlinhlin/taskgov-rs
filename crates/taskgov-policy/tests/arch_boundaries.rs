//! Layer 2 Deterministic Engineering Gate: Workspace Architecture & Module Boundary Enforcer.
//!
//! Parses every `crates/*/Cargo.toml` and verifies the strict acyclic dependency DAG,
//! `#![forbid(unsafe_code)]` isolation, and zero direct Win32 mutations inside pure policy modules.

#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("workspace root")
        .to_path_buf()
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

    // Verify pure policy modules (`engine.rs`, `engine_subsystems.rs`, `fsm.rs`, `config.rs`) never invoke Win32 actuators.
    for pure_rel in [
        "crates/taskgov-policy/src/engine.rs",
        "crates/taskgov-policy/src/engine_subsystems.rs",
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
            && setup_main.contains("#[forbid(unsafe_code)]\nmod ps_helpers;"),
        "taskgov-setup/src/main.rs must enforce #[forbid(unsafe_code)] on i18n, installer, and ps_helpers"
    );

    // Anti-God-file LOC gate: every `.rs` source file across all crates must remain <= 900 LOC.
    let mut violations = Vec::new();
    check_rs_loc_recursive(&root.join("crates"), 900, &mut violations);
    assert!(
        violations.is_empty(),
        "Anti-God-file LOC gate violated (>900 LOC): {:?}",
        violations
    );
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
