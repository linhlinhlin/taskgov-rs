# TaskGov-RS v0.3 — Deterministic Windows Process Manager & Proactive Resource Governor

Workspace Rust hoàn chỉnh cho **Project 14: TaskGov-RS** — Trình quản lý tiến trình Windows, bộ điều phối tài nguyên chủ động khép kín vòng lặp (`WinLAVD`, Bounded Conformal PID + Anytime-Valid Betting e-CUSUM, Multi-Resource QoS theo từng tài nguyên độc lập, Adaptive `uPIP-WCT`, Event-Driven `SetWinEventHook` + Least-Privilege Session-1→0 Relay), 24/7 Windows Service + Named Pipe IPC, TUI (`ratatui`), và Local MCP JSON-RPC 2.0.

![TaskGov-RS v0.3 Hardware Benchmark Summary](docs/taskgov_benchmark_summary.png)

## Kiến trúc 4 Crate & 5 Đột phá Kỹ thuật v0.3

- **`crates/taskgov-sys`** (biên `unsafe` cô lập duy nhất, RAII 100% trên mọi `HANDLE` / `SC_HANDLE` / `HWCT` / `PDH_HQUERY` / `HWINEVENTHOOK` / `SECURITY_DESCRIPTOR`):
  - **Independent Multi-Resource Ownership & Faithful Restoration (`actuator.rs`, `process_qos.rs`)**: Đọc/ghi/khôi phục nguyên trạng 6 thuộc tính OS qua `VerifiedProcessHandle` chống PID-reuse TOCTOU: `PriorityClass`, `SetProcessDefaultCpuSets` (theo đúng hợp đồng `ERROR_INSUFFICIENT_BUFFER`), `SetProcessAffinityMask`, `ProcessPowerThrottling` (giữ nguyên EcoQoS/HighQoS/Default gốc cho các bit được hỗ trợ), `ProcessMemoryPriority`, và `ProcessIoPriority` (`NtQuery/SetInformationProcess(0x21)` — từ chối rõ ràng giá trị kernel không xác định thay vì ép về `Normal`). Khôi phục chọn lọc theo mặt nạ độc lập `ResourceRestoreMask` (`priority`, `cores`, `power_throttling`, `memory_priority`, `io_priority`) để mọi quy tắc (kể cả `eco_qos = "default"`) chỉ hoàn nguyên đúng tài nguyên đã chạm mà không ghi đè thay đổi của ứng dụng trên các tài nguyên khác.
  - **Bounded Event-Driven Foreground Hook (`win_event.rs`)**: `ForegroundEventWatcher` dùng `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` chế độ `WINEVENT_OUTOFCONTEXT` với vòng lặp `MsgWaitForMultipleObjectsEx(200 ms)` + cờ hủy độc lập `stop_flag` bảo đảm thoát hữu hạn khi khởi động quá hạn (`<= 3.2 s`) hoặc `Drop` (`~215 ms` cộng jitter lịch chạy ngay cả khi `PostThreadMessageW(WM_QUIT)` thất bại); `query_verified_foreground()` tái xác thực live `(pid, Option<creation_time_100ns>)` (không dùng sentinel `0`) và xóa tường minh khi không còn cửa sổ foreground.
  - **Least-Privilege Dual Named Pipe IPC (`ipc.rs`, `service.rs`)**: Tách biệt pipe quản trị (`\\.\pipe\taskgov-rs-v1`, ACL mặc định LocalSystem/Admin) khỏi pipe relay foreground chuyên biệt (`\\.\pipe\taskgov-rs-v1-fg`, SDDL `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)` chỉ cho phép `ping` và `set_foreground_pid`, từ chối tuyệt đối `set_dry_run` và `stop`).
  - **Unified Topology Partitioner (`HybridPE` + `UniformSmtReserve`)**, **Power Plan (`power_plan.rs`)**, **High-Res Sensing (`HighResTimer`, `QpcClock`, `NamedMutex`)**, và **Zero-Syscall Thread Aggregate Counters** (`process.rs`: đọc `read_unaligned` trong đúng giới hạn `valid_len`/`entry_end` của buffer `NtQuerySystemInformation` hiện hữu).
- **`crates/taskgov-core`** (`#![forbid(unsafe_code)]`):
  - **Zero-Syscall Voluntary-Wait-Gated `WinLAVD` (`lavd.rs`)**: Lấy cảm hứng từ `scx_lavd` (Changwoo Min, Linux `sched_ext` 2024–2026), giải quyết vấn đề đặc thù Windows 11 userspace nơi `ContextSwitches` gộp cả đổi ngữ cảnh tự nguyện và cưỡng chế (involuntary preemption). Gating bằng `wait_signal = 0.70 * sync_wait_ratio + 0.30 * waiting_ratio` với dốc bão hòa `((wait_signal - 0.12)/0.28).clamp(0,1)` cùng ngưỡng slice và tần suất chuyển đổi để phân tách dịch vụ nền nhạy độ trễ khỏi tiến trình tính toán lô trùng tên binary với **0 syscall phụ**.
  - **Bounded Conformal PID Heuristic + Anytime-Valid Betting e-CUSUM (`conformal.rs`)**:
    - *Bounded Conformal PID Heuristic* (lấy cảm hứng từ Angelopoulos, Candès & Tibshirani, NeurIPS'23/24): kết hợp bộ dự báo xu hướng `D`, bù phân vị giới hạn `P`, và tích phân tiếp tuyến bão hòa chuẩn hóa theo dung lượng cửa sổ `I` (`W=32`) cùng đường bao cực đại với phân vị thực nghiệm — là heuristic điều khiển hữu hạn nhằm phản hồi trơn không windup (không tuyên bố định lý bao phủ tiệm cận không giới hạn của bài báo gốc).
    - *Betting e-CUSUM e-detector* (Shin, Ramdas & Rinaldo, NEJSDS'24; Waudby-Smith & Ramdas, JRSS-B'24): dùng e-value có điều kiện dự báo được $e_t = 1 + \lambda(X_t - \mu_0) > 0$ thỏa $\mathbb{E}[e_t \mid \mathcal{F}_{t-1}] \le 1$ dưới giả thuyết biên $\mathbb{E}[X_t \mid \mathcal{F}_{t-1}] \le \mu_0$ (khớp chính xác $\mu_0 = \text{budget} / B_{\max}$ với mọi `budget >= 0.4 ms`), với thống kê $M_t = \min(10^4, \max(1, M_{t-1}) \cdot e_t) \ge 0$ bảo đảm chặn dưới Average Run Length không tiệm cận $\mathbb{E}_\infty[N^*] \ge 100$ tick yên tĩnh (kiểm chứng Monte-Carlo 600 luồng giả thuyết biên đạt `emp_arl >= 100.0`).
  - **Control-Plane Telemetry Split (`collector.rs`)**: Tắt `include_network` (`GetIfTable2`) trong preset vòng kín không đầu `governor_with_restraints`, đồng thời cung cấp `SampleOptions::governor_diagnostic` giữ `include_network = true` cho `wtm watch` và `wtm tui`.
- **`crates/taskgov-policy`** (`#![forbid(unsafe_code)]`):
  - **Typestate FSM (`ProcessGovState`) + Independent `ResourceOwnership` + Urgency-Tiered Backoff (`engine.rs`, `fsm.rs`, `config.rs`)**: Từ chối `PriorityTarget::Realtime` trong cấu hình tự động/luật tĩnh; bảo vệ tiến trình `Realtime` (`base_priority >= 24`) khỏi cả ProBalance lẫn hạ mức ưu tiên / `EcoQosTarget::Default` từ luật tĩnh, đồng thời giải phóng CPU pool/QoS mà không hạ mức ưu tiên khi tiến trình đang bị kìm hãm được nâng lên `Realtime` từ bên ngoài (và tự giải phóng 0-syscall nếu chỉ chạm priority); lưu thang khẩn cấp bảo vệ `0..=4` để `ForegroundWindow`/`WctBlocker` lập tức phá backoff sinh ra từ `LavdLatencyCritical`.
  - **Dual Formal BFS Verification & 5,000-Tick DST**:
    - **Single-FSM BFS (`formal_fsm_model_check.rs`)**: Duyệt `124` trạng thái / `1,754` chuyển tiếp qua `7` bất biến `I1`–`I7` (**0 phản ví dụ**, `level_mismatches=0`, `preview_os_restores=0`, `fresh_protection_breaks=40`).
    - **Bounded-Depth Composition BFS (`formal_composition_model_check/`, `depth <= 8`)**: Duyệt trực tiếp trên `GovernorEngine` thật qua **`246` trạng thái / `4,577` chuyển tiếp** trên 3 hồ sơ (`StaticThrottle+ProBalance`, `ProBalance+WinLAVD+ExternalRealtime`, `StaticEcoDefaultOnly`), mô hình hóa độc lập cả 5 tài nguyên OS và áp `RestoreProcess` theo đúng `restore_mask` (`C1`–`C6`, `partial_rollback=41`, `composed=21`, `lavd=92`, `rt_release=92`, `eco_default=8`, **0 phản ví dụ** trong không gian mô hình và độ sâu đã duyệt).
    - **5,000-Tick Bit-Exact Virtual-Clock DST (`dst_governor_sim.rs`, digest `0x6c9f7aff5c8b6f36`)**: `1,242` quyết định, `524` enforced, `42` uPIP, `10` deadlocks, `13` refault backoffs, `17/17` power switches/restores.
- **`crates/taskgov-cli`** (`#![forbid(unsafe_code)]`, binary `wtm`):
  - CLI mô-đun (`commands.rs`, `commands_govern.rs`), **Session-1→Session-0 Foreground Relay (`wtm service relay`)** kết nối mặc định vào pipe đặc quyền tối thiểu `\\.\pipe\taskgov-rs-v1-fg`, tái xác thực `(pid, Option<creation_time_100ns>)` trên mỗi sự kiện & heartbeat `4 s`, neo `creation_time_100ns` live ngay tại dịch vụ đặc quyền khi relay người dùng chuẩn gặp cửa sổ Administrator, hỗ trợ xóa tường minh `pid: null`, và chỉ ghi nhận gửi thành công khi nhận `ok == true`; TUI 4 tab (`wtm tui`), **Local MCP JSON-RPC 2.0**, và **bộ benchmark phần cứng 5 suite AB/BA** (`wtm bench --suite all`).

## Kết quả Thực nghiệm Phần cứng (Intel Core i5-10300H 4C/8T Uniform, Windows 11 Build 26300, `release-fast`, `docs/bench_final_results.json`)

- **Thiết lập đo**: Suite 1, Suite 2 và Suite 5 chạy **4 lượt AB/BA đối xứng** (`repeats=2`); Suite 3 chạy thứ tự cố định (`Blind` → `SmartTrim v2`); Suite 4 là cửa sổ `15` tick @ `1000 ms`.
- **Kiểm soát nhiễu & tính công bằng**: `high_res_timer_active = true` (xác thực thực tế từ mọi probe và mọi luồng `__lc-worker` `6/6`), `debug_assertions = false`, `stutter_threshold_ms = 16.67` (60 Hz); Suite 1 dùng luồng monitor đối xứng (`ABOVE_NORMAL` + `include_network=false`) trên cả 5 chiến lược; Suite 5 giữ cố định `enable_multi_resource_qos = true` trên cả hai nhánh có điều phối để cô lập biến duy nhất `enable_lavd_protection`. Mọi benchmark cô lập vào PID con và giữ mở `HANDLE` con cho tới khi luồng monitor dừng.

### Suite 1 — 16-Thread CPU + 2 MiB Memory-Stride Saturation (Interactive Frame Latency, 4 lượt AB/BA)

| Chiến lược | Mẫu `N` | `p50` (ms) | `p95` (ms) | `p99` (ms) | `MAX` (ms) | Jank `>16.67ms` | Thông lượng nền (`Mops/s`) | Hành động |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `1. Baseline (Windows Default)` | 337 | 41.23 | 58.39 | 61.23 | 64.47 | 331 | 1,944.6 | 0 |
| `2. Priority Only (BelowNormal, tĩnh +150ms)` | 3,181 | 0.25 | 0.52 | 0.73 | 7.22 | **0** | **1,901.0** | 0 |
| `3. BackgroundPool Only (SMT)` | 2,972 | 0.30 | 0.77 | 8.15 | 130.60 | 17 | 1,475.0 | 0 |
| `4. Static Full L3 (Prio+Pool+Eco, tĩnh +150ms)` | 3,138 | 0.27 | 0.52 | **0.65** | **0.83** | **0** | 1,471.9 | 0 |
| `5. TaskGov-RS v0.3 Closed-Loop (tự động)` | 3,132 | 0.27 | 0.52 | **0.67** | **0.87** | **0** | **1,726.4** | 4 |

- `per_run_p99_ms` của `TaskGov-RS v0.3 Closed-Loop`: **`[0.74, 0.68, 0.53, 0.67] ms`** (cả 4/4 lượt đều `< 0.75 ms`, `0/3,132` khung trễ `> 16.67 ms`).
- So với `Baseline`: giảm `p99` **`-98.9%` (`91.9x`, `61.23 -> 0.67 ms`)**, giảm `MAX` **`-98.6%` (`64.47 -> 0.87 ms`)**, cắt jank `331 -> 0`.
- So với `Static Full L3`: cao hơn **`+17.3%` thông lượng nền (`1,471.9 -> 1,726.4 Mops/s`)** với `p99` (`0.67` vs `0.65 ms`) và `MAX` (`0.87` vs `0.83 ms`) tương đương.
- **Lưu ý trung thực**: So với `Priority Only` tĩnh tại `+150 ms`, vòng kín tự động giảm `MAX` **`8.3x` (`7.22 -> 0.87 ms`)** nhưng có thông lượng nền thấp hơn **`-9.2%` (`1,901.0 -> 1,726.4 Mops/s`)** trên bài tải một tiến trình tính toán thuần này; ngoài ra đầu đo mô phỏng khoảng ngủ + công việc tổng hợp nội bộ chứ không phải tải yêu cầu đến độc lập (open-loop arrival).

### Suite 2 — Real Win32 `NamedMutex` Priority Inversion (4 lượt AB/BA, Adaptive 35 ms WCT)

| Chiến lược | `ACQS` | `p50` (ms) | `p95` (ms) | `p99` (ms) | `MAX` (ms) | Stutters `>16.67ms` | `WCT` | `uPIP` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `1. Baseline (No Governor)` | 3,023 | 0.00 | 8.65 | 57.25 | 77.03 | 78 | 119 | 0 |
| `2. Naive ProBalance (uPIP-WCT OFF)` | 1,353 | 6.57 | 28.61 | 31.40 | 34.17 | 352 | 225 | 0 |
| `3. TaskGov-RS (uPIP-WCT ON)` | **1,680** | 6.76 | **7.38** | **7.78** | **28.04** | **4** | 132 | **4** |

- `per_run_p99_ms` của `TaskGov-RS (uPIP-WCT ON)`: **`[7.63, 7.69, 8.01, 7.57] ms`** — **4/4 lượt đều `< 8.1 ms`** (dưới ngưỡng 60 Hz `16.67 ms`).
- So với `Naive ProBalance`: giảm `p95` **`-74.2%`**, giảm `p99` **`-75.2%` (`31.40 -> 7.78 ms`)**, giảm `MAX` **`-17.9%` (`34.17 -> 28.04 ms`)**, cắt stutters `>16.67ms` **`-98.9%` (`352 -> 4`)**, tăng số lần lấy khóa **`+24.2%` (`1,353 -> 1,680`)**.
- So với `Baseline`: giảm `p99` **`-86.4%` (`57.25 -> 7.78 ms`)** và giảm stutters **`-94.9%` (`78 -> 4`)**.

### Suite 5 — Single-Variable `WinLAVD` Ablation (Mixed Hog + LC Background RPC Service, Multi-Resource QoS Held Constant)

Hai tiến trình nền chạy đồng thời với **cùng tên tệp thực thi `wtm.exe`**, **không có allowlist hay luật theo tên**: (1) `__stress-worker` 16 luồng tính toán lô, và (2) `__lc-worker` 6 luồng RPC nền đánh thức mỗi `2 ms`. Cả nhánh `Naive` và `TaskGov-RS v0.3` đều bật cùng cấu hình `enable_multi_resource_qos = true` (biến chính sách thay đổi duy nhất giữa hàng 2 và hàng 3 là `enable_lavd_protection: false -> true`).

| Chiến lược | `LC RPCs` | `p50` (ms) | `p95` (ms) | `p99` (ms) | `p99.9` (ms) | Jank `>16.67ms` | `LC_LAVD` | `HG_LAVD` | `LC_R` | `HG_R` | `Hog Mops/s` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `1. Baseline (No Governor)` | 2,161 | 39.27 | 64.98 | 67.90 | 120.00 | 2,144 | 16.64 | 0.14 | 0 | 0 | 1,895.3 |
| `2. Naive ProBalance (WinLAVD OFF, QoS ON)` | 10,774 | 6.04 | 11.68 | 15.28 | 19.57 | 45 | 51.00 | 0.27 | 5 | 4 | 1,261.0 |
| `3. TaskGov-RS v0.3 (WinLAVD ON, QoS ON)` | **25,600** | **1.53** | **1.91** | **6.84** | **12.89** | **2** | **58.32** | **0.04** | **4** | **4** | 1,152.1 |

- `per_run_p99_ms` của `TaskGov-RS v0.3`: **`[9.87, 1.89, 1.89, 8.04] ms`** (cả 4/4 lượt `< 10 ms`, đối chiếu Naive `[15.71, 15.27, 15.21, 13.29] ms` và Baseline `[76.38, 65.57, 68.19, 65.61] ms`).
- **Phân tách điểm heuristic không syscall phụ (`WinLAVD`)**: `LC_LAVD = 58.32` vs `HG_LAVD = 0.04` (chênh lệch **`+58.28` điểm** trên thang `0–100` giữa hai tiến trình trùng tên `wtm.exe`; lưu ý đây là khoảng tách điểm heuristic bị chặn, không phải độ chính xác phân loại chuẩn hóa).
- So với `Naive ProBalance` (cô lập duy nhất `WinLAVD`): giảm `p50` **`-74.6%`**, giảm `p95` **`-83.7%`**, giảm `p99` **`-55.2%` (`15.28 -> 6.84 ms`)**, giảm `p99.9` **`-34.2%` (`19.57 -> 12.89 ms`)**, cắt jank `>16.67ms` **`-95.6%` (`45 -> 2`)**, và tăng số RPC hoàn thành **`+137.6%` (`10,774 -> 25,600`)**, đổi lại thông lượng batch hog giảm `-8.6%` (`1,261.0 -> 1,152.1 Mops/s`).
- So với `Baseline`: giảm `p99` **`-89.9%`**, cắt jank **`-99.9%` (`2,144 -> 2`)**, tăng số RPC hoàn thành **`11.85x`**.
- **Lưu ý trung thực**: Tổng `LC_R = 4` trên 4 lượt (so với `5` của Naive) cho thấy tiến trình LC vẫn ghi nhận 4 sự kiện bị kìm hãm thoáng qua (không phải 0 tuyệt đối) trước khi/giữa các nhịp được `WinLAVD` nhả ra; dữ liệu thực đo vẫn cho thấy 2 lượt đạt `p99 = 1.89 ms` và 2 lượt `8.04–9.87 ms`.

### Suite 3 & Suite 4 — Refault-Aware SmartTrim v2 & Steady-State Overhead KPI

| Suite | So sánh / Mục tiêu | Đối chứng / Giới hạn | TaskGov-RS v0.3 | Kết quả thực đo |
|---|---|---|---|---|
| **3. SmartTrim (280 MiB, 8s)** | `Blind Periodic (2s)` vs `SmartTrim v2` | `4` trims, `286,888` PF (`281.0 MiB` RSS) | **`2` trims, `2` backoffs, `143,448` PF** (`281.0 MiB` RSS) | **`-50.0%` page faults (cùng mức RSS)** |
| **4. Steady-State KPI (15 ticks @ 1s)** | `< 1.0%` CPU, `< 35 MiB` RSS, `0` leak | `1.0%` / `35 MiB` / `0` | **`0.141%` Avg CPU (max `0.56%`), `9.82 MiB` Peak RSS, `98 -> 98 (+0)`** | **PASS 3/3 KPI** *(Dry-Run, tắt GPU PDH)* |

## Giới hạn Trung thực & Phạm vi Kiểm chứng

1. **Giới hạn phân loại `WinLAVD` & tỷ lệ chờ tức thời**: Các dịch vụ tính toán lai có lượng tử dài (`> 3 ms`) và ít luồng chờ (`wait_signal < 0.12`) sẽ bị phân vào `BatchHog` và cần luật tĩnh `exempt_from_probalance = true`. Ngoài ra tổng `ContextSwitches` có thể sụt khi luồng thoát (`saturating_sub` làm mất phần chênh của luồng còn lại trong tick đó), và tỷ lệ luồng đang chờ tại thời điểm chụp chỉ là ước lượng gián tiếp cho voluntary wait.
2. **Phạm vi cài đặt Windows SCM Session-0 thực tế**: Kiến trúc 2 pipe (`admin` + `-fg` SDDL `AU=GRGW`), tái xác thực `creation_time_100ns`, và `ForegroundEventWatcher` đã được kiểm thử thực thi live qua Named Pipe ở chế độ `--console`; đăng ký/khởi chạy native SCM Session-0 chạy dưới `LocalSystem` kết nối từ tài khoản người dùng chuẩn Session-1 cần quyền Administrator vẫn chưa chạy end-to-end trong phiên không nâng quyền.
3. **Phần cứng Hybrid P/E thật**: Bộ phân vùng `HybridPE` đã được kiểm thử đơn vị trên mô hình topology giả lập; toàn bộ số đo phần cứng 5 suite thực hiện trên CPU đồng nhất 4C/8T (`UniformSmtReserve`) với 4 lượt AB/BA (mẫu mô tả, chưa đủ rộng để suy diễn khái quát liên máy).
4. **Phạm vi Composition BFS & tiêm lỗi kernel thật**: Composition BFS duyệt trong độ sâu hữu hạn `depth <= 8` trên 3 hồ sơ chính sách cố định (`246` trạng thái / `4,577` chuyển tiếp) và không thay thế kiểm thử tiêm lỗi kernel Win32 thật giữa chừng một batch gọi API cho `PartialRollbackFailed`.
5. **Cửa sổ KPI 15 giây & đường công cụ MCP thủ công**: Suite 4 đo 15 tick @ 1s ở chế độ Dry-Run tắt GPU PDH; độ ổn định 24/7 ở chế độ Enforce bật GPU PDH cần thử nghiệm dài hạn riêng.

## Cổng Xác minh Tất định & Cách chạy

```powershell
# 1. Cổng xác minh cục bộ (rustfmt --check + Clippy -D warnings + 57 tests + 246-state Composition BFS + 124-state FSM BFS + 5000-tick DST + Contracts + release-fast)
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\verify.ps1

# 2. Chạy trọn bộ benchmark phần cứng 5 suite AB/BA (Saturation, Priority-Inversion, Refault, KPI, Mixed WinLAVD)
.\target\release-fast\wtm.exe bench --suite all --threads 16 --duration-secs 5 --repeats 2 --probe-interval-ms 5 --out docs/bench_final_results.json

# 3. Chạy dịch vụ nền (console/SCM) + Session-1 Foreground Relay (pipe đặc quyền tối thiểu `-fg`)
.\target\release-fast\wtm.exe service run --console --no-gpu
.\target\release-fast\wtm.exe service relay
.\target\release-fast\wtm.exe service query --cmd conformal

# 4. Chạy TUI, Watch (giữ live RX/TX), Governor, hoặc Local MCP Server (stdio)
.\target\release-fast\wtm.exe tui --config taskgov.toml
.\target\release-fast\wtm.exe watch --count 5 --interval-ms 1000 --no-gpu
.\target\release-fast\wtm.exe govern --config taskgov.toml --count 10
.\target\release-fast\wtm.exe mcp --config taskgov.toml
```
