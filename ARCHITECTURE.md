# TaskGov-RS Architecture — DDD Modular Monolith & 7-Layer Deterministic Codebase

> Distilled from Aleksey Kladov (**matklad**)'s flat Rust workspace ergonomics, **Eric Evans / Vaughn Vernon** Domain-Driven Design (DDD) Bounded Contexts, **TigerBeetle TigerStyle** (explicit upper bounds, zero production panics/unwraps), **John Ousterhout**'s Deep Modules, and **Lauren Tan (`@poteto`)**'s 7-Layer Deterministic Engineering stack.

---

## 1. Bird's-Eye Map: 5 DDD Bounded Contexts (Flat Modular Monolith)

TaskGov-RS is structured as a **strictly acyclic 5-crate Modular Monolith** under `crates/`. Each crate represents one DDD Bounded Context with explicit dependency inversion, `#![forbid(unsafe_code)]` outside the OS adapter boundary, and a compiler/CI-enforced **`<= 750 LOC` anti-God-file ceiling** across every production `.rs`, `.html`, `.css`, and `.js` source file.

```text
  BC-5: Deployment & Supervision         BC-4: Presentation & Control Plane (Composition Root)
  ┌──────────────────────────────┐       ┌──────────────────────────────────────────────────┐
  │ crates/taskgov-setup         │       │ crates/taskgov-cli (#![forbid(unsafe_code)])     │
  │  • Frameless Win11 Installer │       │  • wtm service (24/7 host + Dual Named Pipe IPC) │
  │  • XPRESS_HUFF Offline EXE   │       │  • wtm gui (Native Win32 Persistent DIB + SDF)   │
  │  • Job Object Supervisor     │       │  • wtm web (Loopback HTTP + Modular web/assets/) │
  │  • tools/build_msi.ps1 (MSI) │       │  • wtm tui (ratatui) / wtm mcp / wtm bench       │
  └──────────────┬───────────────┘       └───────────────────────┬──────────────────────────┘
                 │ (zero core/policy/cli deps)                   │ orchestrates
                 │                                               ▼
                 │                       ┌──────────────────────────────────────────────────┐
                 │                       │ BC-3: Governance Policy Domain                   │
                 │                       │ crates/taskgov-policy (#![forbid(unsafe_code)])  │
                 │                       │  • Pure Domain: ProcessGovState Typestate FSM,   │
                 │                       │    ResourceOwnership, GovernorEngine (0 Win32)   │
                 │                       │  • Application Service: GovernorRuntime,         │
                 │                       │    Zero-TOCTOU Manual/Tree/Affinity/Dump actions │
                 │                       │  • Verification: 124-state FSM BFS, 246-state    │
                 │                       │    Composition BFS, 5,000-tick Bit-Exact DST     │
                 │                       └───────────────────────┬──────────────────────────┘
                 │                                               │ consumes telemetry DTOs
                 │                                               ▼
                 │                       ┌──────────────────────────────────────────────────┐
                 │                       │ BC-2: Telemetry & Sensing Domain                 │
                 │                       │ crates/taskgov-core (#![forbid(unsafe_code)])    │
                 │                       │  • Value Objects: ProcessIdentity (pid+ct_100ns) │
                 │                       │  • WinLAVD v3 (0-syscall voluntary-wait scorer)  │
                 │                       │  • Bounded Conformal PID + Betting e-CUSUM       │
                 │                       │  • WctDependencyGraph (deadlock isolation)       │
                 │                       │  • Bounded RingBuffer + SystemCollector          │
                 │                       └───────────────────────┬──────────────────────────┘
                 │                                               │ calls safe RAII ports
                 ▼                                               ▼
  ┌─────────────────────────────────────────────────────────────────────────────────────────┐
  │ BC-1: OS Kernel Adapter (Infrastructure — Sole `unsafe` Quarantine)                     │
  │ crates/taskgov-sys                                                                      │
  │  • VerifiedProcessHandle (Zero-TOCTOU pid + creation_time_100ns + IsProcessCritical)    │
  │  • Transactional OS Actuators (Priority, CPU Sets, Affinity, EcoQoS, Mem/IO Priority)   │
  │  • NtQuerySystemInformation(5/8) zero-syscall thread states, PDH GPU/VRAM/Engines       │
  │  • WCT (mutex-serialized), SCM Services, StartupApproved, LOAD_LIBRARY_SEARCH_SYSTEM32  │
  │  • Persistent 32-bit DIB Backbuffer + Pure-Rust SDF AA & Bezier Compositor              │
  └─────────────────────────────────────────────────────────────────────────────────────────┘
```

---

## 2. Core Invariants (Enforced Deterministically, Not Just Prose)

| Layer | Invariant | Automated Enforcement |
|---|---|---|
| **L1: Codebase Shape** | Illegal states unrepresentable (`ProcessGovState` typestate FSM, exclusive `GuiOverlay` modal union, `ProcessIdentity` 64-bit value object, `ResourceRestoreMask` independent 5-resource ownership) | Rust type system + `taskgov-policy` / `taskgov-cli` |
| **L1: Anti-God-File** | Every production `.rs` file AND every modular web asset (`.html`/`.css`/`.js`) `<= 750 LOC` | `arch_boundaries.rs` (`cargo test`) |
| **L2: Static Analysis** | `#![forbid(unsafe_code)]` on `taskgov-core`, `taskgov-policy`, `taskgov-cli`, `native_gui/{aa,brand_vec}`, `taskgov-setup/{i18n,installer,ps_helpers,scripts}`; `unwrap_used = "deny"`, `expect_used = "deny"`, `panic = "deny"`, `dbg_macro = "deny"`, `todo = "deny"`, `unimplemented = "deny"` in non-test code | `Cargo.toml` + `clippy.toml` + `cargo clippy --workspace --all-targets -- -D warnings` |
| **L2: Security Gates** | Strict `script-src 'self'; style-src 'self'; require-trusted-types-for 'script'` CSP (zero inline `<script>`, `<style>`, or `style="..."` in `index.html`), `COOP`/`CORP`/`Permissions-Policy`, zero XSS sinks (`innerHTML`/`eval`/etc.) in `web/assets/*.js`, least-privilege `-fg` pipe isolation, `LOAD_LIBRARY_SEARCH_SYSTEM32` for `dbghelp.dll` | `arch_boundaries.rs` + `web_console_contracts.rs` + `cli_and_service_contracts.rs` |
| **L3: Cross-Boundary Parity** | Rust `serde_json` wire contract fields verified against `web/assets/*.js`; pure frontend domain logic verified with `node --test` + `node --check` | `arch_boundaries.rs` + `web/assets/domain.test.mjs` + `tools/verify.ps1` |
| **L4: Formal Methods** | Exhaustive 124-state FSM BFS (`I1`–`I7`) + 246-state / 4,577-transition Composition BFS directly over `GovernorEngine` (`C1`–`C6`) | `formal_fsm_model_check.rs` + `formal_composition_model_check/` |
| **L5: Runtime & DST** | TigerStyle buffer caps (`MAX_PDH_BUFFER_BYTES`, `MAX_SCM_ENUM_BYTES`, `MAX_IPC_FRAME_BYTES`, `RingBuffer`), 5,000-tick bit-exact DST (`0x6c9f7aff5c8b6f36`), `2×120s` GPU-ON combined soak (`<1%` CPU, `<35 MiB` RSS, `0` leak) | `dst_governor_sim.rs` + `tools/verify_soak_ui_service.ps1` |
| **L6: Feedback Loop** | Single-command `tools/verify.ps1` + identical `.github/workflows/ci.yml` + `TASKGOV_WEB_DIR` hot-reload containment for sub-second UI iteration | `tools/verify.ps1` + `.github/workflows/ci.yml` |

---

## 3. What Does NOT Belong Where (Boundary Law)

- **`crates/taskgov-sys` MUST NOT** contain scheduling heuristics, ProBalance hysteresis, UI copy, or policy decisions — it only wraps Win32/NT APIs in RAII types and enforces kernel safety guards (`VerifiedProcessHandle`, `IsProcessCritical`, `Realtime`, protected OS services).
- **`crates/taskgov-core` MUST NOT** import `taskgov-policy` or `taskgov-cli`, nor execute OS mutations — it strictly senses, scores (`WinLAVD`, `Conformal`, `WCT`), and aggregates read-only snapshots.
- **`crates/taskgov-policy` pure domain modules (`engine.rs`, `engine_subsystems.rs`, `engine_types.rs`, `fsm.rs`, `config.rs`) MUST NOT** call Win32 actuators directly; all OS execution lives in the Application Service layer (`executor.rs`, `manual.rs`, `manual_ops.rs`, `manual_ext.rs`).
- **`crates/taskgov-cli/src/web/assets/domain.js` MUST NOT** touch `document` or `window` DOM APIs — it stays 100% pure JS so `node --test` verifies sorting, grouping, tree building, 64-bit `BigInt` affinity masks, and Command Palette fuzzy ranking deterministically in milliseconds.
- **`crates/taskgov-setup` MUST NOT** depend on `taskgov-core`, `taskgov-policy`, `taskgov-cli`, `serde`, or `clap`, keeping the thin Windows 11 installer `~424 KiB` stripped.
