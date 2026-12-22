# TaskGov-RS v0.2 — Deterministic Windows Process Manager & Proactive Resource Governor

Workspace Rust hoàn chỉnh cho **Project 14: TaskGov-RS** — Trình quản lý tiến trình Windows, bộ điều phối tài nguyên chủ động khép kín vòng lặp, 24/7 Windows Service + Named Pipe IPC, giao diện TUI (`ratatui`), và máy chủ Local MCP JSON-RPC 2.0.

![TaskGov-RS Hardware Benchmark Summary](docs/taskgov_benchmark_summary.png)

## Kiến trúc 4 Crate & 4 Đột phá Hệ thống

- **`crates/taskgov-sys`** (biên `unsafe` cô lập duy nhất, RAII 100% trên mọi `HANDLE` / `SC_HANDLE` / `HWCT` / `PDH_HQUERY`):
  - **Zero-TOCTOU Transactional Actuation (`VerifiedProcessHandle`)**: Mở `HANDLE` một lần, đối chiếu `GetProcessTimes` (`creation_time_100ns`) chống PID reuse, chụp đầy đủ `SavedProcessState` (kiểm tra lỗi tường minh cả `GetPriorityClass`, `GetProcessDefaultCpuSets` theo đúng hợp đồng `ERROR_INSUFFICIENT_BUFFER`, và `GetProcessAffinityMask` khi cần), rollback tự động nếu một bước thất bại, và mang theo bản chụp gốc bên trong `SysError::PartialRollbackFailed` (không gán nhầm thành `AccessDenied`) để hàng đợi `PendingRestore` tự phục hồi.
  - **Unified Topology Partitioner (`HybridPE` + `UniformSmtReserve`)**: Tự tách P-core/E-core trên CPU lai **và** tách trọn 1 lõi vật lý (cả cặp SMT) trên CPU đồng nhất đa lõi (ví dụ 4C/8T).
  - **High-Res Sensing & 24/7 Service IPC**: `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` (`HighResTimer::is_high_resolution()`), `QpcClock`, `NamedMutex`, `NamedPipeServer` (`PIPE_REJECT_REMOTE_CLIENTS`, khung `<= 1 MiB`), Windows SCM (`service.rs`, chỉ công bố `SERVICE_RUNNING` sau khi warm-up telemetry và `GovernorRuntime` khởi tạo xong), Ctrl+C + RAII `Drop` cho mọi trạng thái đã cưỡng chế (`ProBalance + StaticRule + PowerPlan`), và `query_thread_wait_chain_fast` (`WCT_OUT_OF_PROC_FLAG`, không COM RPC stall).
- **`crates/taskgov-core`** (`#![forbid(unsafe_code)]`):
  - `RingBuffer<T>` $O(1)$ đủ 5 chiều **CPU / RAM / Disk I/O / Network / GPU**, `build_process_tree` chống PID reuse, `build_app_groups`, lọc giải mã thread chỉ cho PID tiền cảnh + nhận diện CPU% tick #1 có kiểm tra `FILETIME`.
  - **Empirical ACI-Inspired Conformal Latency Controller (`AdaptiveConformalLatency`)**: Bộ điều khiển phân vị thực nghiệm lấy cảm hứng từ ACI (Gibbs & Candès 2021) trong cửa sổ trượt `W=32` với $\alpha_t \in [0.001, 0.35]$ bị chiếu vào khoảng chặn và kẹp tại cực đại cửa sổ (lưu ý: bộ điều khiển thực nghiệm có chặn, không phải chứng minh bao phủ không giới hạn của phiên bản lý thuyết chưa chiếu).
  - **Wait-Chain Dependency Graph (`WctDependencyGraph`)**: Tách tiến trình chặn phi chu trình (cần kế thừa ưu tiên) khỏi các nút **thực sự nằm trong chu trình deadlock** (`FG -> A -> B -> C -> B` chỉ cô lập `{B, C}`, không dán nhãn nhầm `A`).
- **`crates/taskgov-policy`** (`#![forbid(unsafe_code)]`):
  - **Typestate FSM (`ProcessGovState` gồm `PendingRestore` & `enforced_level`) + Bounded Exhaustive BFS Model Checking**: Duyệt toàn bộ **`124` trạng thái đạt được / `1,754` phép chuyển** của mô hình FSM trừu tượng trên đủ 4 tầng lattice (`L0..L3`) qua `7` bất biến tường minh `I1`–`I7` (**`level_mismatches = 0`**, **`preview_os_restores = 0`**, **`fresh_protection_breaks = 40`**); bảo toàn bản chụp OS gốc qua `AccessDenied`, lỗi khôi phục tạm thời (`PendingRestore` và `static_pending_restore`), kết hợp `StaticRule + ProBalance`, và yêu cầu GUID khôi phục hợp lệ trước mọi lần đổi Power Plan.
  - **WCT-Driven Userspace Priority Inheritance + Bounded Sticky Lease (`uPIP-Lease`, mặc định `5s`)**: Giải tỏa đảo ngược ưu tiên liên tiến trình cho cả ProBalance lẫn các quy tắc tĩnh tiết giảm tài nguyên (`priority`, `eco_qos`, `core_tier`, `affinity_mask`).
  - **Conformal Escalation Lattice (`L0 < L1 < L2 < L3`)**: Giữ `L1PriorityOnly` khi jitter nằm trong SLA (bảo toàn thông lượng nền so với `Static Full L3`), chỉ leo thang `L2/L3` khi cả cận thực nghiệm lẫn jitter đo trực tiếp vượt ngân sách.
  - **Refault-Aware SmartTrim v2 (`MemoryGuard`)**: Chỉ ghi nhận cooldown sau khi OS xác nhận cắt tỉa thành công, theo dõi `page_fault_rate_per_sec` hậu cắt tỉa và backoff lũy thừa (`2x..16x`) để giảm bão lỗi trang.
  - **5,000-Tick Bit-Exact Virtual-Clock DST (`dst_governor_sim.rs`, ghim regression oracle `0x8cd98e3de3ce243c`)** kiểm thử toàn bộ ProBalance, StaticRule, PowerProfile (`17` lần chuyển và `17` lần hoàn nguyên có xác nhận), uPIP-Lease, Deadlock, SmartTrim v2, và 10% lỗi khôi phục tạm thời + **Architecture DAG & `<= 900` LOC Gate (`arch_boundaries.rs`)**.
- **`crates/taskgov-cli`** (`#![forbid(unsafe_code)]`, binary `wtm`):
  - CLI (`list`, `inspect`, `ports`, `topology`, `watch`, `config`, `govern`, `priority`, `place`, `eco`, `trim`, `power`), **24/7 Service & Named Pipe IPC** (`wtm service <run|status|query|install|uninstall>`), TUI 4 tab đồng bộ chặt hàng đang chọn và `ProcessIdentity` qua mọi thao tác sắp xếp/lọc/làm mới (`wtm tui`), **Local MCP Server** JSON-RPC 2.0 (9 công cụ chỉ đọc + 1 công cụ điều khiển có cổng, kiểm tra chặt kiểu tham số & biên `u32` trả `-32602`, chặn dòng `> 1 MiB`), và bộ benchmark 4 suite cô lập hoàn toàn vào PID con của benchmark và giữ mở `HANDLE` con cho tới khi luồng monitor kết thúc (`wtm bench`).

## Kết quả Thực nghiệm Phần cứng (Intel Core i5-10300H 4C/8T Uniform, Windows 11 Build 26300, `release-fast`, `docs/bench_final_results.json`)

- **Thiết lập đo**: Suite 1 và Suite 2 chạy 4 lượt AB/BA đối xứng (`repeats=2`); Suite 3 chạy thứ tự cố định (`Blind` -> `SmartTrim v2`); Suite 4 là cửa sổ quan sát đơn `15` tick @ `1000 ms`.
- **Xác thực thời gian & cô lập**: Cờ `high_res_timer_active = true` được ghi nhận trực tiếp từ mọi bộ định thời `HighResTimer` của luồng probe; `debug_assertions = false`; ngưỡng đếm jank/stutter cố định là **`> 16.67 ms`** (`stutter_threshold_ms = 16.67`, khung 60 Hz); mọi can thiệp của benchmark bị cô lập hoàn toàn vào PID con của benchmark với `HANDLE` tiến trình giữ mở tới khi luồng monitor dừng.

### Suite 1 — 16-Thread CPU + 2 MiB Memory-Stride Saturation (Interactive Frame Latency, 4 lượt AB/BA)

*Ghi chú quy trình*: Các chiến lược tĩnh (`Priority Only`, `BackgroundPool Only`, `Static Full L3`) được áp sau `150 ms` kể từ khi sinh tiến trình worker; mọi chiến lược đều bỏ qua `700 ms` khởi động đầu của luồng probe như nhau trước khi ghi mẫu.

| Chiến lược | Mẫu `N` | `p50` (ms) | `p95` (ms) | `p99` (ms) | `MAX` (ms) | Jank `>16.67ms` | Thông lượng nền (`Mops/s`) | Hành động |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `1. Baseline (Windows Default)` | 2,197 | 2.74 | 3.49 | 3.96 | 5.17 | 0 | 1,951.2 | 0 |
| `2. Priority Only (BelowNormal, tĩnh +150ms)` | 3,276 | 0.03 | 0.52 | **0.53** | 0.69 | 0 | **1,834.0** | 0 |
| `3. BackgroundPool Only (SMT)` | 3,188 | 0.06 | 0.57 | 3.11 | 5.64 | 0 | 1,483.7 | 0 |
| `4. Static Full L3 (Prio+Pool+Eco, tĩnh +150ms)` | 3,234 | 0.06 | 0.52 | 0.55 | 7.11 | 0 | 1,446.0 | 0 |
| `5. TaskGov-RS Closed-Loop ACI (tự động)` | 3,267 | 0.03 | 0.51 | **0.53** | **0.62** | 0 | **1,757.8** | 4 |

- `per_run_p99_ms` của `Closed-Loop ACI`: **`[0.53, 0.53, 0.52, 0.53] ms`** (ổn định qua cả 4 lượt AB/BA).
- So với `Baseline`: `Closed-Loop ACI` giảm `p99` **`-86.7%` (`7.5x`, `3.96 -> 0.53 ms`)** và giảm `MAX` `5.17 -> 0.62 ms`.
- So với `Static Full L3`: `Closed-Loop ACI` bảo toàn **`+21.6%` thông lượng nền (`1,757.8` vs `1,446.0 Mops/s`)** với `p99` tương đương (`0.53` vs `0.55 ms`) và `MAX` thấp hơn (`0.62` vs `7.11 ms`).
- **Lưu ý trung thực**: Trên tải CPU+bộ nhớ đồng nhất 4C/8T này, `Priority Only (BelowNormal)` áp tĩnh tại `+150 ms` đạt `p99` gần như tương đương (`0.53 ms`) với thông lượng nền cao hơn `+4.3%` (`1,834.0` vs `1,757.8 Mops/s`, tức `Closed-Loop ACI` thấp hơn `-4.2%`); nguyên nhân cụ thể của mức chênh `-4.2%` này (ví dụ độ trễ vòng lặp điều phối 500 ms so với chi phí lấy mẫu nền) chưa được tách riêng bằng dấu vết thời gian can thiệp.

### Suite 2 — Real Win32 `NamedMutex` Priority Inversion (4 lượt AB/BA)

| Chiến lược | `ACQS` | `p50` (ms) | `p95` (ms) | `p99` (ms) | `MAX` (ms) | Stutters `>16.67ms` | `WCT` | `uPIP` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `1. Baseline (No Governor)` | 1,087 | 19.24 | 26.50 | 29.15 | 31.87 | 619 | 63 | 0 |
| `2. Naive ProBalance (uPIP-WCT OFF)` | 1,188 | 6.58 | 27.78 | 29.98 | 33.98 | 467 | 85 | 0 |
| `3. TaskGov-RS (uPIP-WCT ON, Lease 5s)` | **1,667** | 6.80 | **7.34** | **24.41** | **30.87** | **28** | 44 | **4** |

- `per_run_p99_ms` của `TaskGov-RS (uPIP-WCT ON)`: **`[25.07, 7.73, 8.94, 24.81] ms`** (còn dao động ở 2 lượt có pha cạnh tranh khóa trước khi hết vòng phát hiện WCT; tổng số lượt khôi phục uPIP là `4` trên 4 lượt đo, so với `39` lượt trước khi có `uPIP-Lease` ở `D02`).
- So với `Naive ProBalance (uPIP OFF)`: `uPIP-Lease` giảm `p95` **`-73.6%`**, giảm `p99` **`-18.6%`**, giảm `MAX` **`-9.1%`**, cắt stutters `>16.67ms` **`-94.0%` (`467 -> 28`)**, và tăng số lần khóa thành công **`+40.3%` (`1,188 -> 1,667`)**.
- So với `Baseline`: `uPIP-Lease` giảm `p95` **`-72.3%`**, giảm `p99` **`-16.3%`**, cắt stutters `>16.67ms` **`-95.5%` (`619 -> 28`)**, và tăng số lần khóa thành công **`+53.4%` (`1,087 -> 1,667`)**.

### Suite 3 & Suite 4 — Refault-Aware SmartTrim v2 & Steady-State Overhead KPI

| Suite | So sánh / Mục tiêu | Đối chứng / Giới hạn | TaskGov-RS v0.2 | Kết quả thực đo |
|---|---|---|---|---|
| **3. SmartTrim (280 MiB, 8s, thứ tự cố định)** | `Blind Periodic (2s)` vs `SmartTrim v2` | `4` trims, `285,864` PF (`281.0 MiB` RSS) | **`2` trims, `2` backoffs, `143,448` PF** (`281.0 MiB` RSS) | **`-49.8%` page faults (cùng mức RSS)** |
| **4. Steady-State KPI (15 ticks @ 1s)** | `< 1.0%` CPU, `< 35 MiB` RSS, `0` leak | `1.0%` / `35 MiB` / `0` | **`0.215%` Avg CPU (max `0.74%`), `9.82 MiB` Peak RSS, `97 -> 97 (+0)`** | **PASS 3/3 KPI** *(Dry-Run, tắt GPU PDH)* |

## Giới hạn Trung thực & Phạm vi Kiểm chứng

1. **Phạm vi kiểm chứng hình thức BFS**: Bộ kiểm chứng BFS duyệt toàn bộ `124` trạng thái đạt được / `1,754` phép chuyển của hàm thuần `step_probalance_fsm` qua 7 bất biến `I1`–`I7`; các đường dẫn tương tác của `GovernorEngine` (`StaticRule + ProBalance`, `PendingRestore` khi `ProBalance` tắt sau `PartialRollbackFailed`, `ForegroundSubtree -> ForegroundWindow`, ưu tiên khôi phục chặt hơn `ApplyStaticRule`/`MemoryGuard`, và `PowerProfile` `17/17`) được kiểm thử riêng bằng các bài test đơn vị ở `policy_engine_unit.rs` + `blocker_regressions.rs` và DST 5,000 bước ở `dst_governor_sim.rs` (không có phép tiêm lỗi Win32 thực tế cho `PartialRollbackFailed`).
2. **Windows SCM Session 0 vs Foreground Window**: Khi chạy dưới dạng native Windows Service trong Session 0, `GetForegroundWindow()` không thể nhìn thấy cửa sổ tương tác của Session 1 nếu chưa có user-session helper agent đi kèm; vòng đời Named Pipe IPC và dịch vụ đã được kiểm thử thực thi ở chế độ `--console` tương tác (chưa chạy cài đặt SCM thật cần quyền Administrator).
3. **Phần cứng Hybrid P/E thật**: Bộ phân vùng `HybridPE` đã được kiểm thử đơn vị trên mô hình topology giả lập, còn đo thực địa thực hiện trên CPU đồng nhất 4C/8T (`UniformSmtReserve`).
4. **Khôi phục EcoQoS & Realtime**: `restore_verified_controls` đưa EcoQoS về `EcoQosState::Default` và ánh xạ các lớp ưu tiên không hỗ trợ (như `REALTIME_PRIORITY_CLASS`) về `Normal` thay vì đọc trạng thái `ProcessPowerThrottling` gốc trước khi can thiệp.
5. **Cửa sổ KPI 15 giây**: Suite 4 đo 15 tick @ 1s trong chế độ Dry-Run tắt GPU PDH; số tăng handle ròng `+0` trong 15 giây không thay thế kiểm thử tải bền bỉ 24/7 ở chế độ Enforce có GPU PDH.

## Cổng Xác minh Tất định & Cách chạy

```powershell
# 1. Chạy toàn bộ cổng xác minh (Clippy -D warnings + 43 tests + Formal BFS 124 states + 5000-tick DST + Contracts + release-fast)
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\verify.ps1

# 2. Chạy bộ benchmark 4 suite đầy đủ (Suite 1 & 2 AB/BA, cô lập PID benchmark)
.\target\release-fast\wtm.exe bench --suite all --threads 16 --duration-secs 5 --repeats 2 --probe-interval-ms 5 --out docs/bench_final_results.json

# 3. Chạy dịch vụ nền (chế độ console test không cần quyền Admin) & truy vấn qua Named Pipe IPC
.\target\release-fast\wtm.exe service run --console --no-gpu
.\target\release-fast\wtm.exe service status --json
.\target\release-fast\wtm.exe service query --cmd conformal

# 4. Chạy TUI, Governor, hoặc Local MCP Server (stdio)
.\target\release-fast\wtm.exe tui --config taskgov.toml
.\target\release-fast\wtm.exe govern --config taskgov.toml --count 10
.\target\release-fast\wtm.exe mcp --config taskgov.toml
```
