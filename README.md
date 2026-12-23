<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/taskgov_hero_dark.png">
  <img src="docs/taskgov_hero_light.png" width="100%" alt="TaskGov — The Wiii Lab · Deterministic Windows Resource Governor">
</picture>

# TaskGov-RS v0.6 — Living Telemetry & Deterministic Windows Resource Governor

Workspace Rust hoàn chỉnh thuộc **The Wiii Lab** (`https://github.com/the-wiii-lab`) cho **Project 14: TaskGov-RS** — Trình quản lý tiến trình Windows, bộ điều phối tài nguyên chủ động khép kín vòng lặp (`WinLAVD v3`, Bounded Conformal PID + Anytime-Valid Betting e-CUSUM, Multi-Resource QoS theo từng tài nguyên độc lập, Adaptive `uPIP-WCT`, Event-Driven `SetWinEventHook` + Least-Privilege Session-1→0 Relay), 24/7 Windows Service + Zero-Clone Monotonic-Revision Cached Named Pipe IPC, hệ nhận diện sống **The Wiii Lab × TaskGov (`Neko Peek` động theo tải thực + tư thế nghỉ `Nap` khi tạm dừng)** đồng nhất từ SVG nguồn tới icon thanh tác vụ `HICON` & `.ico`, bộ cài nhanh gốc Windows 11 không hộp kiểm **`TaskGovSetup.exe` (`421.5 KiB` bản stripped)** tự động nhận diện giao diện Sáng/Tối & ngôn ngữ Việt/Anh, giao diện tương tác trực tiếp với hành động hệ điều hành thật có kiểm chứng Zero-TOCTOU (**Hạ ưu tiên + EcoQoS**, **Khôi phục**, **Thu gọn RAM đo giải phóng thực**, lọc trực tiếp `WM_CHAR`, tab **Cổng mạng**, và Inspector có **sparkline CPU trực tiếp + phân bổ Handle nhân**) theo hệ màu cảm nhận **OKLCH Sáng/Tối đạt chuẩn WCAG 2.2 AA (`>= 4.5:1`)** + **song ngữ Việt/Anh (`VI`/`EN`)** + **động cơ vật lý lò xo giải tích (`Spring1D`)** + **bộ kết xuất DIB bền vững khử răng cưa giải tích SDF 100% Rust thuần & Per-Monitor DPI v2** (**Native Win32 `wtm gui`**, **Zero-Dependency Local Web Console `wtm web`**, và **TUI 5 chiều `wtm tui`**), cùng Local MCP JSON-RPC 2.0.

![TaskGov-RS — The Wiii Lab Brand & Optical Scale System](docs/taskgov_brand_sheet.png)
![TaskGov-RS Native Windows 11 Fast Installer — Dark](docs/taskgov_setup_installer.png)
![TaskGov-RS Native Windows 11 Fast Installer — Light](docs/taskgov_setup_light.png)
![TaskGov-RS First-Run 2-Step Welcome Onboarding](docs/taskgov_gui_welcome.png)
![TaskGov-RS Native Win32 Desktop Console — Dark VI](docs/taskgov_gui_console.png)
![TaskGov-RS Native Win32 Desktop Console — Light VI](docs/taskgov_gui_light.png)
![TaskGov-RS Native Win32 Desktop Console — Performance](docs/taskgov_gui_performance.png)
![TaskGov-RS Native Win32 Desktop Console — Ports](docs/taskgov_gui_ports.png)
![TaskGov-RS Loopback Web Console — Dark VI](docs/taskgov_web_console.png)
![TaskGov-RS Loopback Web Console — Light VI](docs/taskgov_web_light.png)
![TaskGov-RS Interactive Process Inspector & Live OS Actions](docs/taskgov_web_inspector.png)
![TaskGov-RS Live Windows 11 Comparative SOTA Benchmark](docs/taskgov_sota_comparison.png)
![TaskGov-RS v0.3 Hardware Benchmark Summary](docs/taskgov_benchmark_summary.png)
![TaskGov-RS v0.3 Real-World Cargo+FFmpeg & Combined UI+Service GPU-ON Soak](docs/taskgov_realworld_and_soak.png)

## Kiến trúc 5 Crate & Đột phá Kỹ thuật v0.6

- **`crates/taskgov-sys`** (biên `unsafe` cô lập duy nhất, RAII 100% trên mọi `HANDLE` / `SC_HANDLE` / `HWCT` / `PDH_HQUERY` / `HWINEVENTHOOK` / `SECURITY_DESCRIPTOR`):
  - **Independent Multi-Resource Ownership & Faithful Restoration (`actuator.rs`, `process_qos.rs`)**: Đọc/ghi/khôi phục nguyên trạng 6 thuộc tính OS qua `VerifiedProcessHandle` chống PID-reuse TOCTOU: `PriorityClass`, `SetProcessDefaultCpuSets` (theo đúng hợp đồng `ERROR_INSUFFICIENT_BUFFER`), `SetProcessAffinityMask`, `ProcessPowerThrottling` (giữ nguyên EcoQoS/HighQoS/Default gốc cho các bit được hỗ trợ), `ProcessMemoryPriority`, và `ProcessIoPriority` (`NtQuery/SetInformationProcess(0x21)` — từ chối rõ ràng giá trị kernel không xác định thay vì ép về `Normal`). Khôi phục chọn lọc theo mặt nạ độc lập `ResourceRestoreMask` (`priority`, `cores`, `power_throttling`, `memory_priority`, `io_priority`) để mọi quy tắc (kể cả `eco_qos = "default"`) chỉ hoàn nguyên đúng tài nguyên đã chạm mà không ghi đè thay đổi của ứng dụng trên các tài nguyên khác.
  - **Bounded Event-Driven Foreground Hook (`win_event.rs`)**: `ForegroundEventWatcher` dùng `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` chế độ `WINEVENT_OUTOFCONTEXT` với vòng lặp `MsgWaitForMultipleObjectsEx(200 ms)` + cờ hủy độc lập `stop_flag` bảo đảm thoát hữu hạn khi khởi động quá hạn (`<= 3.2 s`) hoặc `Drop` (`~215 ms` cộng jitter lịch chạy ngay cả khi `PostThreadMessageW(WM_QUIT)` thất bại); `query_verified_foreground()` tái xác thực live `(pid, Option<creation_time_100ns>)` (không dùng sentinel `0`) và xóa tường minh khi không còn cửa sổ foreground.
  - **Least-Privilege Dual Named Pipe IPC & Anti-Squatting (`ipc.rs`, `service.rs`)**: Tách biệt pipe quản trị (`\\.\pipe\taskgov-rs-v1`, ACL mặc định LocalSystem/Admin + `FILE_FLAG_FIRST_PIPE_INSTANCE` chống chiếm chỗ pipe) khỏi pipe relay foreground chuyên biệt (`\\.\pipe\taskgov-rs-v1-fg`, SDDL `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)` chỉ cho phép `ping` và `set_foreground_pid`, từ chối tuyệt đối `set_dry_run` và `stop`).
  - **Persistent 32-bit DIB Backbuffer, Pure-Rust Analytical SDF + 4×4 SSAA Bézier Compositor (`native_gui/{aa.rs, brand_vec.rs, gdi.rs, mod.rs}`), Per-Monitor DPI v2, Native `HICON`, Dynamic DWM Chrome, Real `HWND` Probe, & Thread-Safe WCT**: Loại bỏ hoàn toàn cấp phát bitmap kernel mỗi khung hình bằng `PersistentBackBuffer` tái sử dụng (`GdiFlush` đồng bộ sau `BitBlt` và trước khi đổi cỡ), kết xuất hình học khử răng cưa tuyến tính chính xác (`aa.rs` + `brand_vec.rs`, `#![forbid(unsafe_code)]`, 0 `gdiplus.dll`, 0 crate ngoài) cho góc bo, biểu đồ, vùng tô mờ, icon quang học và logo **The Wiii Lab × TaskGov `Neko Peek`**, kết hợp chữ ClearType `Segoe UI Variable` / `Cascadia Mono`, Per-Monitor DPI v2 (`WM_DPICHANGED`, `WM_GETMINMAXINFO`), con trỏ tương tác `IDC_HAND` + `WM_MOUSELEAVE`, icon thanh tác vụ 32-bit `CreateIconIndirect` (mặt nạ AND 1-bpp khởi tạo đầy đủ), và cố định **`24 -> 24 (+0)`** đối tượng GDI trên mọi màn hình.
  - **Unified Topology Partitioner (`HybridPE` + `UniformSmtReserve`)**, **Power Plan (`power_plan.rs`)**, **High-Res Sensing (`HighResTimer`, `QpcClock`, `NamedMutex`)**, và **Zero-Syscall Thread Aggregate Counters** (`process.rs`: đọc `read_unaligned` trong đúng giới hạn `valid_len`/`entry_end` của buffer `NtQuerySystemInformation` hiện hữu).
- **`crates/taskgov-core`** (`#![forbid(unsafe_code)]`):
  - **Zero-Syscall CPU-Bounded Voluntary-Wait `WinLAVD v3` (`lavd.rs`)**: Lấy cảm hứng từ `scx_lavd` (Changwoo Min, Linux `sched_ext` 2024–2026), giải quyết hai bài toán thực tế trên Windows 11 userspace: (1) *involuntary preemption thrashing* qua `wait_signal = 0.70 * sync_wait_ratio + 0.30 * waiting_ratio` với dốc bão hòa `((wait_signal - 0.12)/0.28).clamp(0,1)`, và (2) *oversized thread-pool condvar spoofing* phát hiện từ đo trực tiếp `ffmpeg.exe` (`libx264` 33–51 luồng đốt 52–99% CPU nhưng ~60% luồng pool đỗ trên condvar) qua hệ số suy giảm bão hòa `hog_attenuation = ((50.0 - cpu_percent)/15.0).clamp(0,1)` cùng trần `cpu_percent <= 40.0` cho nhóm `LatencyCritical` — giữ **0 syscall phụ**.
  - **Bounded Conformal PID Heuristic + Anytime-Valid Betting e-CUSUM (`conformal.rs`)**:
    - *Bounded Conformal PID Heuristic* (lấy cảm hứng từ Angelopoulos, Candès & Tibshirani, NeurIPS'23/24): kết hợp bộ dự báo xu hướng `D`, bù phân vị giới hạn `P`, và tích phân tiếp tuyến bão hòa chuẩn hóa theo dung lượng cửa sổ `I` (`W=32`) cùng đường bao cực đại với phân vị thực nghiệm — là heuristic điều khiển hữu hạn nhằm phản hồi trơn không windup (không tuyên bố định lý bao phủ tiệm cận không giới hạn của bài báo gốc).
    - *Betting e-CUSUM e-detector* (Shin, Ramdas & Rinaldo, NEJSDS'24; Waudby-Smith & Ramdas, JRSS-B'24): dùng e-value có điều kiện dự báo được $e_t = 1 + \lambda(X_t - \mu_0) > 0$ thỏa $\mathbb{E}[e_t \mid \mathcal{F}_{t-1}] \le 1$ dưới giả thuyết biên $\mathbb{E}[X_t \mid \mathcal{F}_{t-1}] \le \mu_0$ (khớp chính xác $\mu_0 = \text{budget} / B_{\max}$ với mọi `budget >= 0.4 ms`), với thống kê $M_t = \min(10^4, \max(1, M_{t-1}) \cdot e_t) \ge 0$ bảo đảm chặn dưới Average Run Length không tiệm cận $\mathbb{E}_\infty[N^*] \ge 100$ tick yên tĩnh (kiểm chứng Monte-Carlo 600 luồng giả thuyết biên đạt `emp_arl >= 100.0`).
  - **Control-Plane Telemetry Split (`collector.rs`)**: Tắt `include_network` (`GetIfTable2`) trong preset vòng kín không đầu `governor_with_restraints`, đồng thời cung cấp `SampleOptions::governor_diagnostic` giữ `include_network = true` cho `wtm watch` và `wtm tui`.
- **`crates/taskgov-policy`** (`#![forbid(unsafe_code)]`):
  - **Typestate FSM (`ProcessGovState`) + Independent `ResourceOwnership` + Urgency-Tiered Backoff (`engine.rs`, `fsm.rs`, `config.rs`)**: Từ chối `PriorityTarget::Realtime` trong cấu hình tự động/luật tĩnh; bảo vệ tiến trình `Realtime` (`base_priority >= 24`) khỏi cả ProBalance lẫn hạ mức ưu tiên / `EcoQosTarget::Default` từ luật tĩnh, đồng thời giải phóng CPU pool/QoS mà không hạ mức ưu tiên khi tiến trình đang bị kìm hãm được nâng lên `Realtime` từ bên ngoài (và tự giải phóng 0-syscall nếu chỉ chạm priority); lưu thang khẩn cấp bảo vệ `0..=4` để `ForegroundWindow`/`WctBlocker` lập tức phá backoff sinh ra từ `LavdLatencyCritical`.
  - **Zero-TOCTOU Live Operator Controls (`manual.rs`, `executor.rs`, `actuator.rs`)**: Cung cấp 3 hành động tương tác trực tiếp trên từng tiến trình (`Restrain` hạ `BelowNormal` + `EcoQoS`, `Restore` hoàn nguyên bảo toàn nâng cấp `Realtime` ngoài theo `B02`, `Trim` cắt working set đo trực tiếp `rss_before_bytes -> rss_after_bytes` trên cùng 1 `VerifiedProcessHandle`), từ chối an toàn tiến trình nhân (`pid <= 4`), tiến trình tự thân, tiến trình `Realtime` (`base_priority >= 24` lẫn xác thực trực tiếp trên kernel handle), và danh sách dịch vụ hệ thống thiết yếu; mọi ràng buộc thủ công đều được theo dõi độc lập không đè snapshot của `GovernorEngine`, không gây tràn nhật ký dưới chế độ Enforce, và tự động hoàn nguyên 100% qua `restore_all()` / `Drop` kể cả khi thoát bằng `Ctrl-C`.
  - **Dual Formal BFS Verification & 5,000-Tick DST**:
    - **Single-FSM BFS (`formal_fsm_model_check.rs`)**: Duyệt `124` trạng thái / `1,754` chuyển tiếp qua `7` bất biến `I1`–`I7` (**0 phản ví dụ**, `level_mismatches=0`, `preview_os_restores=0`, `fresh_protection_breaks=40`).
    - **Bounded-Depth Composition BFS (`formal_composition_model_check/`, `depth <= 8`)**: Duyệt trực tiếp trên `GovernorEngine` thật qua **`246` trạng thái / `4,577` chuyển tiếp** trên 3 hồ sơ (`StaticThrottle+ProBalance`, `ProBalance+WinLAVD+ExternalRealtime`, `StaticEcoDefaultOnly`), mô hình hóa độc lập cả 5 tài nguyên OS và áp `RestoreProcess` theo đúng `restore_mask` (`C1`–`C6`, `partial_rollback=41`, `composed=21`, `lavd=92`, `rt_release=92`, `eco_default=8`, **0 phản ví dụ** trong không gian mô hình và độ sâu đã duyệt).
    - **5,000-Tick Bit-Exact Virtual-Clock DST (`dst_governor_sim.rs`, digest `0x6c9f7aff5c8b6f36`)**: `1,242` quyết định, `524` enforced, `42` uPIP, `10` deadlocks, `13` refault backoffs, `17/17` power switches/restores.
- **`crates/taskgov-cli`** (`#![forbid(unsafe_code)]`, binary `wtm`, `0` `.unwrap()`/`.expect()` production):
  - **Living Telemetry & Direct-Manipulation Tri-Interface, OKLCH Dual-Polarity Palette, Bilingual VI/EN, Closed-Form Spring Physics & Zero-Clone Cached Service IPC (`service_host.rs`, `service_ipc.rs`, `gui/`, `web/`, `tui/`, `uninstall.rs`)**:
    - **Zero-Clone Revision-Keyed IPC Cache & Safe Manual Action Dispatch (`service_ipc.rs`, `service_host.rs`)**: Khung `"tui_state"` tuần tự hóa trực tiếp qua góc nhìn mượn `ServiceTuiStateRef<'a>` theo khóa `(state_rev, tick_count, dry_run)` tự vô hiệu hóa tức thì sau mọi thao tác thủ công hoặc `restore_all`; lệnh `"process_action"` chỉ khả dụng trên pipe quản trị (bị chặn tuyệt đối trên `<pipe>-fg`), gắn `req_id` + cơ chế dọn slot khi quá hạn và `ClearPendingManualGuard` RAII khi thoát luồng.
    - **`wtm gui`** (`crates/taskgov-cli/src/gui/`): Ứng dụng desktop gốc Win32 HiDPI v2 gồm **5 màn hình đầy đủ** (`Tiến trình`, `Hiệu năng`, `Hoạt động`, `Cổng mạng`, `Chẩn đoán`) với 2 bảng màu **OKLCH Sáng/Tối (WCAG 2.2 AA)**, song ngữ **Việt/Anh**, **Wiii Lab `Neko Peek` sống** (đèn sơn mài lướt trên quỹ đạo theo tải thực, chuyển sang tư thế ngủ `Nap` khi tạm dừng, cache FIFO `<= 12` slot), 4 thanh tải lò xo vi mảnh, thanh lọc trực tiếp `WM_CHAR` (phím `/` + chặn phím tắt khi giữ `Ctrl`/`Alt` hoặc đang gõ), vạch tải CPU ngay trên từng dòng, dòng `Hoạt động` & `Cổng mạng` nhấp để nhảy thẳng vào **Inspector trực tiếp** (có sparkline CPU riêng từng PID, biểu đồ phân bổ Handle nhân và các nút **Hạ ưu tiên / Khôi phục / Thu gọn RAM** thật) — đạt **`0.274%` CPU kết hợp**, **`17.20 MiB` RSS ở 125% HiDPI `1532×941`**, **`24 -> 24 (+0)`** GDI cố định.
    - **`wtm web`** (`crates/taskgov-cli/src/web/`): Máy chủ HTTP cục bộ **0 crate ngoài** chỉ lắng nghe loopback (`127.0.0.1` / `[::1]`, thoát sạch `Ctrl-C` chạy `Drop` hoàn nguyên OS, chống DNS-rebinding `Host`, chống CSRF `Origin`/`Sec-Fetch-Site`, kiểm tra chặt MIME `application/json`, giới hạn yêu cầu `<= 8 KiB` / timeout `2 s`, CSP nghiêm ngặt) với endpoint `POST /api/process-action`, logo `Neko Peek` động theo tải thực + `Nap` khi tạm dừng, thanh tải lò xo vi mảnh, dòng CPU có vạch tải nội tuyến, hộp thoại Process Inspector trực tiếp (`Hạ ưu tiên`/`Khôi phục`/`Thu gọn RAM`, sparkline CPU sống, chống cuộc đua bất đồng bộ giữa các PID bằng `manualActionSeq`), phím tắt (`/`, `1`–`5`, `p`, `t`, `l`), và chuẩn **Modern Web Guidance** (`light-dark(oklch(...))`, View Transitions, `<dialog closedby="any">`, `@container` `390px` 0 tràn ngang).
    - **`wtm tui`** (`crates/taskgov-cli/src/tui/`) & **`wtm uninstall`** (`uninstall.rs`): Giao diện terminal 4 tab `ratatui` với `TerminalGuard` RAII không `.expect()`, cùng trình gỡ cài đặt sạch theo chuẩn Windows Installed Apps.
  - CLI mô-đun (`cli_args.rs` đóng hộp `Box<...>` giữ khung ngăn xếp gọn trên debug Windows, `commands.rs`, `commands_govern.rs`), **Session-1→Session-0 Foreground Relay (`wtm service relay`)**, **Local MCP JSON-RPC 2.0**, và **bộ benchmark phần cứng 6 suite AB/BA**.
- **`crates/taskgov-setup`** (binary `TaskGovSetup.exe`, **`421.5 KiB` bản stripped**, `#[forbid(unsafe_code)]` trên `i18n.rs` + `installer.rs` + `ps_helpers.rs`, cô lập Win32/GDI+ trong `brand_gdip.rs` + `win_gui.rs` + `win_ipc.rs`):
  - **Zero-Checkbox Windows 11 Native Fast Installer (Wiii Lab Neko Peek Bézier + Native `HICON` + WCAG AA + Bilingual VI/EN + Auto Light/Dark + Critically-Damped Spring Progress)**: Tự động nhận diện giao diện Sáng/Tối Windows (`AppsUseLightTheme`) và ngôn ngữ Tiếng Việt (`GetUserDefaultUILanguage`, ghi đè được qua `--lang vi|en --theme light|dark`), cửa sổ không viền bo góc gốc Windows 11 (`DWMWCP_ROUND`, Per-Monitor DPI v2, GDI+ cubic Bézier `Neko Peek`, icon thanh tác vụ `PixelFormat32bppPARGB` + mặt nạ 1-bpp khởi tạo đầy đủ, chữ `Segoe UI Variable`, kiểm định WCAG AA tự động trên cả 2 giao diện), thanh tiến trình vận hành bằng lò xo tắt dần tới hạn giải tích đơn điệu tuyệt đối.
  - **Bảo mật & Độ tin cậy cấp Production**: Truyền 100% tham số PowerShell qua biến môi trường `$env:TASKGOV_*` (không nội suy chuỗi, miễn nhiễm hoàn toàn với injection dấu nháy đơn ASCII & Unicode `U+2018`–`U+201B`), thoát đối số theo chuẩn `CommandLineToArgvW`, bắt buộc `https://` (chặn hạ cấp redirect sang `http://`), tự kiểm tra toàn vẹn **FIPS 180-4 SHA-256** bằng Rust thuần đối chiếu `SHA256SUMS.txt`, hoán đổi nhị phân nguyên tử có tự động rollback bản cũ khi lỗi, giám sát dịch vụ nền không cửa sổ console (`--supervise`) bằng **Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`)** + backoff khôi phục sự cố (0 VBScript), kiểm tra sẵn sàng Named Pipe bằng `OVERLAPPED` I/O có timeout cứng & hủy đồng bộ an toàn, bảo toàn `REG_EXPAND_SZ` + phát `WM_SETTINGCHANGE`, và launcher không cửa sổ console (`--launch-gui`) cho shortcut Desktop / Start Menu.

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

### Suite 6 — Real-World Parallel `cargo build --release -j 8` + `ffmpeg` 1080p60 x264 (`docs/bench_realworld_results.json`)

Thử nghiệm thực tế đúng đề bài Project 14: biên dịch song song workspace Rust 8 crate (`cargo +1.97.1 build --release -j 8`) **đồng thời** mã hóa video `ffmpeg -c:v libx264 -preset slow -threads 16` (`1920x1080@60`, `SYS_CPU = 99.2%`), đo độ mượt khung hình của cửa sổ Win32 `HWND` đơn luồng thật (`NativeWindow` `800x480` double-buffered GDI `BitBlt` + `PeekMessageW` ở `CurrentPriority = 8`, không dùng boost giả `SendMessageTimeoutW` chéo luồng) qua 4 lượt AB/BA (`12 s/lượt`), chỉ kìm hãm đúng cây con `cargo`/`rustc`/`ffmpeg`.

| Chiến lược | Khung vẽ `N` | Frame `p50` (ms) | Frame `p95` (ms) | Frame `p99` (ms) | GDI Paint `p95` (ms) | GDI Paint `MAX` (ms) | Jank `>16.67ms` | Cargo Builds | Hành động |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `1. Baseline (No Governor)` | 3,317 | 4.81 | 9.78 | 14.32 | 5.24 | 30.55 | 10 | 4 | 0 |
| `2. TaskGov-RS v0.3 Closed-Loop (Enforce)` | **4,382** (`+32.1%`) | **1.10** (`-77.1%`) | **5.53** (`-43.4%`) | **8.23** (`-42.5%`) | **1.36** (`-74.1%`) | **8.38** (`-72.6%`) | **1** (`-90.0%`) | **4** *(cửa sổ 12s)* | 442 |

- `per_run_p99_ms`: Baseline `[15.60, 14.56, 9.30, 15.16] ms` vs TaskGov-RS **`[9.22, 6.01, 6.66, 9.15] ms`** (thắng **4/4** lượt).
- **Lưu ý trung thực**: Suite 6 đặt `cpu_threshold_percent = 6.0` và `sustain_ticks = 1` (so với mặc định `20%` / `2` tick) để bắt kịp 8 tiến trình `rustc.exe` chia nhau CPU song song; số bản build hoàn tất `4 -> 4` là chỉ số đếm nguyên thô trên cửa sổ 12 s nên không phân giải được sai khác thời gian biên dịch nhỏ bên trong một lượt; và đỉnh đơn lẻ `MAX` khung tổng ở nhánh Governor có 1 mẫu `39.31 ms` (so với `33.36 ms` Baseline, còn phần `GDI Paint MAX` thuần giảm từ `30.55 -> 8.38 ms`, `0` khung rơi) xảy ra ở nhịp spawn loạt 8 `rustc.exe` mới trước khi chu kỳ polling `400 ms` kịp phát hiện PID mới — phản ánh đúng trần vật lý của bộ điều phối userspace rời rạc so với bộ lập lịch trong kernel.

### Combined `UI + Service` GPU-ON Multi-Minute Soak KPI (`docs/soak_ui_service_results.json`)

Đo ngoài tiến trình bằng Windows Kernel `Get-Process` + bảng kernel handle `wtm inspect --handles` trên **2 pha × 120 giây** bật đầy đủ **GPU PDH ON** chu kỳ `1 s`, kèm 1 cú nổ tải 16 luồng giữa phiên (`tools/verify_soak_ui_service.ps1`):

| Cấu hình chạy đồng thời (120 s, GPU PDH ON) | Chế độ gắn UI | CPU kết hợp (`Svc + UI`) | Peak RSS kết hợp (`Svc + UI`) | App Handle Leak (`File/Proc/Mutant/Key/Pcw/ALPC`) | UI Handles (`start -> end`) | GDI Objects (`start -> end`) | Kết luận KPI (`<1%`, `<35 MiB`, `0` leak) |
|---|---|---:|---:|---:|---:|---:|---|
| `wtm service` + `wtm tui` (`ratatui`) | `service_ipc` | **`0.204%`** (`0.148% + 0.056%`) | **`25.86 MiB`** (`14.68 + 11.18`) | **`0`** (`2nd-half delta = 0`) | **`107 -> 107 (0)`** | `n/a` | **PASS ALL** *(GPU 8.3%)* |
| `wtm service` + `wtm gui` (v0.6 Living 125% HiDPI `1532×941` Persistent DIB + SDF AA) | `service_ipc` | **`0.274%`** (`0.129% + 0.145%`) | **`32.00 MiB`** (`14.80 + 17.20`) | **`0`** (`2nd-half delta = 0`) | **`120 -> 120 (0)`** | **`24 -> 24 (0)`** | **PASS ALL** *(GPU 2.0%)* |

### So sánh Thực đo SOTA Trực tiếp trên Cùng Máy Windows 11 (`docs/sota_live_comparison.json`, 2026-12-23)

| Tiêu chí đo | Đối chứng chuẩn ngành | TaskGov-RS v0.6 (thực đo) | Tỉ lệ cải thiện thực tế | Ghi chú trung thực / trần vật lý |
|---|---|---:|---:|---|
| **CPU tĩnh trên cùng máy** | `Taskmgr.exe` Win11 (ổn định 20s sau 10s khởi động): **`4.392%`** | `Svc+GUI` **`0.274%`** / `Svc+TUI` **`0.204%`** | **`16.0×` – `21.5×`** | Đã gồm Neko Peek động, 4 thanh lò xo, thanh lọc sống và 5 tab đầy đủ |
| **RAM (Peak RSS) trên cùng máy** | `Taskmgr.exe` Win11: **`196.50 MiB`** *(Private `96.88 MiB`)* | `Svc+GUI` **`32.00 MiB`** *(riêng HiDPI GUI **`17.20 MiB`**)* | **`6.1×`** *(gộp)* / **`11.4×`** *(UI)* | Gồm bộ đệm HiDPI 32-bit `1532×941` (`5.76 MiB`); vẫn `< 35 MiB` KPI |
| **Số lượng Kernel Handle** | `Taskmgr.exe` Win11: **`1,242 -> 1,240`** | `wtm gui`: **`120 -> 120 (+0)`**, GDI **`24 -> 24 (+0)`** | **`10.3×` ít handle hơn** | 0 rò handle ứng dụng và 0 rò GDI trong suốt 2×120s GPU-ON |
| **Độ trễ đuôi p99 dưới bão hòa 16T** | Bộ lập lịch mặc định Windows 11: **`61.23 ms`** | TaskGov-RS Closed-Loop ACI: **`0.67 ms`** (`0` jank) | **`91.4×` thấp hơn** | Suite 1 AB/BA 4 lượt (`docs/bench_final_results.json`) |
| **Bộ cài nhanh Windows** | Bộ cài Electron/Chromium tham chiếu (~`80–150 MiB`, mốc `110 MiB`) | `TaskGovSetup.exe` bản stripped: **`421.5 KiB`** | **`~267×` nhỏ hơn** | 0 WebView2/Electron, 0 VBScript, tự kiểm tra SHA-256 + Job Object + HICON |
| **Thu thập 4 Hz (`wtm watch`)** | Trước tối ưu (`250 ms` × 15 tick): `0.259%` CPU / `10.3 MiB` | Sau tối ưu (`with_capacity(384)`): **`0.209%` CPU / `9.2 MiB`** | **`-19.3%` CPU, `-1.1 MiB` RSS** | Đạt sàn hiệu năng Win32 thuần; không phóng đại "100×" so với công cụ C/C++ gốc như System Informer (~`25–60 MiB`, `0.4–1.5%` CPU) |

- **Lý do kỹ thuật chọn Native Win32 Persistent DIB + Pure-Rust AA (`wtm gui`) + `ratatui` (`wtm tui`) + Loopback `wtm web` thay cho `eframe`/`wgpu` `egui`**: Bảng tổng quan đề bài liệt kê `egui` và mục bàn giao cho phép `egui/TUI` trong khi KPI cứng buộc **`UI + Service < 35 MiB` Peak RSS**. Ngăn xếp đồ họa OpenGL/wgpu (`eframe`) nạp driver GPU thường tiêu thụ riêng `45–90 MiB` RSS vượt trần KPI; cửa sổ Win32 HiDPI `wtm gui` (`17.20 MiB`, Persistent DIB + SDF AA 100% Rust thuần) gắn thin-client với `wtm service` GPU-ON (`14.80 MiB`) giữ tổng **`32.00 MiB`** (`< 35 MiB`, **`0.274%` CPU**, **`24 -> 24 (+0)`** GDI cố định), đồng thời `wtm web` cung cấp giao diện trình duyệt cục bộ tùy chọn 100% offline không tăng dung lượng dịch vụ.

## Giới hạn Trung thực & Phạm vi Kiểm chứng

1. **Giới hạn phân loại `WinLAVD v3` & độ trễ phát hiện tiến trình mới**: Các dịch vụ tính toán lai đốt `> 40%` CPU toàn máy hoặc có lượng tử dài (`> 3 ms`) và ít luồng chờ (`wait_signal < 0.12`) sẽ bị phân vào `BatchHog` và cần luật tĩnh `exempt_from_probalance = true`. Ngoài ra chu kỳ polling rời rạc (`400–1000 ms`) vẫn có khoảng trễ thoáng qua khi `cargo` sinh loạt tiến trình `rustc.exe` mới (gây 1 mẫu `39.31 ms` ở Suite 6).
2. **Phạm vi cài đặt Windows SCM Session-0 thực tế**: Kiến trúc 2 pipe (`admin` + `-fg` SDDL `AU=GRGW`), anti-squatting `FILE_FLAG_FIRST_PIPE_INSTANCE`, tái xác thực `creation_time_100ns`, và `ForegroundEventWatcher` đã được kiểm thử thực thi live qua Named Pipe ở chế độ `--console`; chạy đăng ký/khởi chạy native SCM Session-0 dưới `LocalSystem` cần quyền Administrator — dùng kịch bản sẵn sàng `tools/verify_scm_session0.ps1` trong PowerShell nâng quyền để xác minh trực tiếp.
3. **Phần cứng Hybrid P/E thật**: Bộ phân vùng `HybridPE` đã được kiểm thử đơn vị trên mô hình topology giả lập; toàn bộ số đo phần cứng 6 suite thực hiện trên CPU đồng nhất 4C/8T (`UniformSmtReserve`) với 4 lượt AB/BA (mẫu mô tả, chưa đủ rộng để suy diễn khái quát liên máy).
4. **Phạm vi Composition BFS & tiêm lỗi kernel thật**: Composition BFS duyệt trong độ sâu hữu hạn `depth <= 8` trên 3 hồ sơ chính sách cố định (`246` trạng thái / `4,577` chuyển tiếp) và không thay thế kiểm thử tiêm lỗi kernel Win32 thật giữa chừng một batch gọi API cho `PartialRollbackFailed`.
5. **Phạm vi soak 2×120 giây vs vận hành 24/7 thực tế**: Cả hai pha soak GPU-ON (`Svc+TUI` và `Svc+GUI`) chạy liên tục 120 giây ở Dry-Run kèm cú nổ tải 16 luồng (tổng handle dịch vụ dao động `+3` trong nửa đầu do worker threadpool `ntdll!TpWorkerFactory`, nửa sau `+0` và 0 rò toàn bộ handle ứng dụng `File/Process/Mutant/Key/PcwObject/ALPC/IoCompletion/Semaphore`); kiểm chứng ổn định 24 giờ+ ở chế độ Enforce thực tế vẫn cần chạy trường diễn riêng.

## Cài đặt Nhanh, Đóng gói & Cổng Xác minh Tất định

```powershell
# 0. Cài đặt nhanh 1 lệnh trên Windows (tải HTTPS + kiểm tra SHA-256 từ GitHub Releases, 0 VBScript)
irm https://raw.githubusercontent.com/linhlinhlin/taskgov-rs/main/tools/install.ps1 | iex

# Hoặc đóng gói bộ phát hành cục bộ (TaskGovSetup.exe + wtm.exe + SHA256SUMS.txt UTF-8 không BOM)
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\package_release.ps1 -Profile release
# Sau đó chạy bộ cài nhanh đồ họa không hộp kiểm trực tiếp từ dist\TaskGov-v0.3.0-win64\TaskGovSetup.exe
# Hoặc gỡ cài đặt sạch mọi lúc:
wtm uninstall

# 1. Cổng xác minh cục bộ (rustfmt --check + Clippy -D warnings + 95 tests + 246-state Composition BFS + 124-state FSM BFS + 5000-tick DST + Contracts + Live Manual OS Actions + WCAG AA + Spring Physics + SDF AA + release-fast)
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\verify.ps1

# 2. Chạy trọn bộ benchmark phần cứng 6 suite AB/BA (gồm Suite 6 thực tế cargo build + ffmpeg + Win32 HWND)
.\target\release-fast\wtm.exe bench --suite all --threads 16 --duration-secs 5 --repeats 2 --probe-interval-ms 5 --out docs/bench_final_results.json
.\target\release-fast\wtm.exe bench --suite real-world --duration-secs 12 --repeats 2 --probe-interval-ms 8 --out docs/bench_realworld_results.json

# 3. Chạy kiểm chứng soak kết hợp UI + Service GPU-ON (2 x 120s cho cả TUI và Win32 GDI GUI)
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\verify_soak_ui_service.ps1 -PhaseDurationSecs 120

# 4. Chạy dịch vụ nền (console/SCM) + bộ ba giao diện Desktop GUI / Loopback Web / TUI + Session-1 Relay
.\target\release-fast\wtm.exe service run --console
.\target\release-fast\wtm.exe gui --welcome
.\target\release-fast\wtm.exe web --bind 127.0.0.1:7842 --welcome
.\target\release-fast\wtm.exe tui
.\target\release-fast\wtm.exe service relay

# 5. Kiểm chứng native Windows SCM Session-0 (chạy 1 lần trong PowerShell Administrator)
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\verify_scm_session0.ps1

# 6. Chạy Watch (giữ live RX/TX), Governor, hoặc Local MCP Server (stdio)
.\target\release-fast\wtm.exe watch --count 5 --interval-ms 1000
.\target\release-fast\wtm.exe govern --config taskgov.toml --count 10
.\target\release-fast\wtm.exe mcp --config taskgov.toml
```
