# TaskGov-RS — Trình Quản lý Tiến trình & Bộ Điều phối Tài nguyên Chủ động (Phase 1 + 2 + 3)

Workspace Rust hoàn chỉnh cho **Project 14: TaskGov-RS** — Trình quản lý tiến trình, bộ điều phối tài nguyên chủ động, giao diện TUI và máy chủ Local MCP trên Windows.

## Kiến trúc 3 Phase

- `crates/taskgov-sys`: Crate **duy nhất** chứa mã `unsafe`, bọc Win32/NT API bằng `windows-sys` và kiểu RAII (`OwnedHandle`, `OwnedWctSession`, `GpuMonitor`, `MibTableGuard`, `LocalAllocGuard`) để loại bỏ rò rỉ `HANDLE`/bộ nhớ khi chạy 24/7.
  - **Giám sát (Phase 1):** `NtQuerySystemInformation`, `NtQueryInformationProcess(ProcessHandleInformation)`, `NtQueryObject(ObjectTypesInformation)`, Wait Chain Traversal, `GetExtendedTcpTable`/`GetExtendedUdpTable`, `GetIfTable2`, `pdh.dll` (GPU Engine/Memory), `GetSystemCpuSetInformation` (P/E-core).
  - **Điều phối (Phase 2 Actuator):** `SetPriorityClass`/`GetPriorityClass`, `SetProcessDefaultCpuSets`/`GetProcessDefaultCpuSets`, `SetProcessAffinityMask`, EcoQoS (`SetProcessInformation` / `ProcessPowerThrottling`), `K32EmptyWorkingSet`, `PowerGetActiveScheme`/`PowerSetActiveScheme`.
- `crates/taskgov-core` (`#![forbid(unsafe_code)]`):
  - `RingBuffer<T>` $O(1)$ lưu lịch sử đủ 5 chiều **CPU / RAM / Disk I/O / Network / GPU**, `build_process_tree` (cộng dồn subtree + chống tái sử dụng PID), `build_app_groups`, `SystemCollector` (double-buffer `HashMap`, cache path & object type names).
- `crates/taskgov-policy` (`#![forbid(unsafe_code)]`):
  - Đọc/ghi luật cấu hình **TOML & YAML** (`GovernorConfig`), **chế độ Dry-Run mặc định (`dry_run = true`)**.
  - **Safe Denylist** tiến trình lõi Windows + bảo vệ toàn bộ nhóm tiến trình cửa sổ tiền cảnh.
  - **ProBalance thích ứng** (hysteresis `sustain_ticks`/`release_ticks`, tự đẩy tiến trình nền sang **E-core** qua CPU Sets + **EcoQoS**, tự khôi phục khi hết tải hoặc quay về tiền cảnh).
  - **SmartTrim (`memory_guard`)** cắt tỉa working-set có điều kiện (chỉ khi RAM vượt ngưỡng + tiến trình nền rảnh + cooldown).
  - **App Power Profiles** tự chuyển Power Plan theo workload và khôi phục khi xong; backoff êm ái khi gặp `ERROR_ACCESS_DENIED` (PPL/anti-cheat).
- `crates/taskgov-cli` (`#![forbid(unsafe_code)]`, binary `wtm`):
  - **Phase 1 (CLI Giám sát):** `wtm list`, `wtm inspect`, `wtm ports`, `wtm topology`, `wtm watch [--no-gpu]`
  - **Phase 2 (Resource Governor):** `wtm config <init|show|validate>`, `wtm govern [--dry-run|--enforce]`, `wtm priority`, `wtm place`, `wtm eco`, `wtm trim`, `wtm power`
  - **Phase 3 (TUI + MCP + Benchmark):**
    - `wtm tui [--config taskgov.toml] [--enforce] [--no-gpu]`: Giao diện TUI 4 tab (`ratatui`) có sparkline lịch sử Ring Buffer, tìm kiếm/lọc, phím tắt điều khiển tiến trình trực tiếp và bật/tắt Dry-Run ↔ Enforce real-time.
    - `wtm mcp [--config taskgov.toml] [--allow-control]`: Local MCP Server JSON-RPC 2.0 qua `stdio` (mặc định chỉ đọc) cho AI coding agent truy vấn ảnh chụp chẩn đoán JSON.
    - `wtm bench [--threads 16] [--duration-secs 5] [--json]`: Thực nghiệm định lượng 16 luồng 100% CPU so sánh độ trễ tiền cảnh (`p50 / p95 / p99 / max ms`) và thông lượng qua 4 chiến lược (Baseline vs. Priority vs. Hybrid E-Core CPU Sets vs. Full TaskGov-RS Governor).

## Biên dịch tối ưu (`x86_64-pc-windows-gnu` hoặc `x86_64-pc-windows-msvc`)

```powershell
# Chạy bằng toolchain GNU (tự đủ linker, không cần Visual Studio)
cargo +stable-x86_64-pc-windows-gnu test --workspace
cargo +stable-x86_64-pc-windows-gnu build --release

# Hoặc dùng toolchain MSVC mặc định (nếu đã cài MSVC v143 + Windows 11 SDK)
cargo test --workspace
cargo build --release

# Kiểm chứng các lệnh Phase 1
.\target\release\wtm.exe watch --count 10
.\target\release\wtm.exe list --tree --top 15
.\target\release\wtm.exe list --group --top 15
.\target\release\wtm.exe ports --listening
.\target\release\wtm.exe topology

# Kiểm chứng các lệnh Phase 2 (Resource Governor)
.\target\release\wtm.exe config init --path taskgov.toml
.\target\release\wtm.exe config validate --config taskgov.toml
.\target\release\wtm.exe govern --config taskgov.toml --count 10           # Dry-Run mặc định (an toàn)
.\target\release\wtm.exe govern --config taskgov.toml --enforce --count 10 # Bật thực thi chủ động
.\target\release\wtm.exe power

# Chạy Phase 3 (Giao diện TUI, MCP Server, Benchmark 16 luồng)
.\target\release\wtm.exe tui --config taskgov.toml                         # Mở giao diện TUI tương tác
.\target\release\wtm.exe mcp --config taskgov.toml                         # Chạy Local MCP Server (stdio)
.\target\release\wtm.exe bench --threads 16 --duration-secs 5              # Benchmark 16 luồng 100% CPU
```
