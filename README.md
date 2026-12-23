<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/taskgov_hero_dark.png">
  <img src="docs/taskgov_hero_light.png" width="100%" alt="TaskGov — The Wiii Lab · Deterministic Windows Resource Governor">
</picture>

# TaskGov-RS v1.0 — DDD Modular Monolith, TigerStyle Zero-God-File Architecture, Strict Trusted-Types CSP, `Ctrl+K` Command Palette, 9-View Task Manager Parity, & Deterministic Windows Resource Governor

Workspace Rust hoàn chỉnh thuộc **The Wiii Lab** (`https://github.com/the-wiii-lab`) cho **Project 14: TaskGov-RS** — xây dựng theo kiến trúc **DDD Modular Monolith 5 Bounded Context** ([`ARCHITECTURE.md`](ARCHITECTURE.md)) với kỷ luật **TigerStyle & 7-Layer Deterministic Codebase** (`clippy.toml` + `unwrap_used/expect_used/panic/dbg_macro/todo/unimplemented = "deny"` ở mức biên dịch, **100% tệp Rust `127/127` và Web Console `15/15` đều `<= 750 LOC`**, tối đa `735 LOC` Rust / `706 LOC` Web, kiểm chứng tự động cả hợp đồng dây dẫn Rust ↔ Web và 8/8 unit test `node --test` trên logic miền thuần), trình quản lý tiến trình Windows & bộ điều phối tài nguyên chủ động khép kín vòng lặp (`WinLAVD v3`, Bounded Conformal PID + Anytime-Valid Betting e-CUSUM, Multi-Resource QoS theo từng tài nguyên độc lập, Adaptive `uPIP-WCT`, Event-Driven `SetWinEventHook` + Least-Privilege Session-1→0 Relay), 24/7 Windows Service + Zero-Clone Monotonic-Revision Cached Named Pipe IPC, hệ nhận diện sống **The Wiii Lab × TaskGov (`Neko Peek` động theo tải thực + tư thế nghỉ `Nap` khi tạm dừng)** đồng nhất từ SVG nguồn tới icon thanh tác vụ `HICON` & `.ico`, **3 định dạng đóng gói phổ quát cho mọi máy Windows 10/11 x64** (**`TaskGovSetup.exe` `424.0 KiB`** bộ cài mỏng, **`TaskGov-Setup-Offline-x64.exe` `2.55 MiB`** bộ cài ngoại tuyến đơn tệp nén `XPRESS_HUFF` + xác thực SHA-256 chạy không cần Internet, và **`TaskGov-v1.0.0-x64.msi` `1.82 MiB`** bộ cài chuẩn Windows Installer x64 nén `LZX:21` kiểm chứng giải nén `msiexec /a`), thiết kế **phẳng không viền 3D + thanh bên studio thu gọn chuẩn Linear / Radix (`236 px ↔ 64 px`) + Command Palette tức thì `0 ms` (`Ctrl+K`) trên cả `wtm gui` lẫn `wtm web`** với **9 màn hình hoàn chỉnh** (**`Tiến trình`** gom cụm mặc định + icon `.exe` thật không nạp `shell32.dll`, **`Hiệu năng`** có biểu đồ từng luồng CPU + **phân tách GPU Engine `3D`/`Copy`/`VideoDecode`**, **`Thống kê`**, **`Vòng đợi`** hiển thị **toàn bộ trạng thái luồng & hàng đợi nhân Windows 0-syscall + chuỗi chờ khóa WCT trực tiếp + đặt CPU Affinity 64-bit**, **`Khởi động`** đọc/bật-tắt Registry `Run`/`StartupApproved`, **`Dịch vụ`** quản lý SCM Start/Stop/Restart có danh sách bảo vệ dịch vụ nhân, **`Hoạt động`**, **`Cổng mạng`**, **`Chẩn đoán`**), Inspector trực tiếp neo cứng `ProcessIdentity` Zero-TOCTOU hiển thị **Per-Process `% GPU` / Dedicated & Shared VRAM**, kèm **End Process Tree** nhân quả, **CPU Affinity 64-bit** hoàn nguyên được, và **Create MiniDump** nạp động `dbghelp.dll` từ `%SystemRoot%\System32` (0 B RAM tĩnh) trên hệ màu **OKLCH Sáng/Tối WCAG 2.2 AA (`>= 4.5:1`)** + **song ngữ Việt/Anh (`VI`/`EN`)** + **lò xo giải tích (`Spring1D`)** + **bộ kết xuất DIB bền vững SDF AA 100% Rust thuần & Per-Monitor DPI v2** (**Native Win32 `wtm gui`**, **Zero-Dependency Modular Local Web Console `wtm web`** đạt chuẩn bảo mật **`script-src 'self'; style-src 'self'; require-trusted-types-for 'script'`** + `0` XSS sink, và **TUI 5 chiều `wtm tui`**), cùng Local MCP JSON-RPC 2.0 và hồ sơ [So sánh Kỹ thuật & Liêm chính Học thuật SOTA (23/12/2026)](docs/SOTA_TECHNICAL_COMPARISON_2026.md).

![TaskGov-RS — The Wiii Lab Brand & Optical Scale System](docs/taskgov_brand_sheet.png)
![TaskGov-RS Native Windows 11 Fast Installer — Dark](docs/taskgov_setup_installer.png)
![TaskGov-RS Native Windows 11 Fast Installer — Light](docs/taskgov_setup_light.png)
![TaskGov-RS First-Run 2-Step Welcome Onboarding](docs/taskgov_gui_welcome.png)
![TaskGov-RS Native Win32 Desktop Console — Dark VI Grouped](docs/taskgov_gui_console.png)
![TaskGov-RS Native Win32 Desktop Console — Command Palette Ctrl+K](docs/taskgov_gui_palette.png)
![TaskGov-RS Native Win32 Desktop Console — Light VI Grouped](docs/taskgov_gui_light.png)
![TaskGov-RS Native Win32 Desktop Console — Performance & Per-Core CPU](docs/taskgov_gui_performance.png)
![TaskGov-RS Native Win32 Desktop Console — Deep Analytics](docs/taskgov_gui_analytics.png)
![TaskGov-RS Native Win32 Desktop Console — All-Thread States & Wait Chains](docs/taskgov_gui_wait_chains.png)
![TaskGov-RS Native Win32 Desktop Console — Windows Services Manager](docs/taskgov_gui_services.png)
![TaskGov-RS Native Win32 Desktop Console — Ports](docs/taskgov_gui_ports.png)
![TaskGov-RS Loopback Web Console — Dark VI Grouped](docs/taskgov_web_console.png)
![TaskGov-RS Loopback Web Console — Command Palette Ctrl+K & Strict CSP](docs/taskgov_web_palette.png)
![TaskGov-RS Loopback Web Console — Light VI Expanded Group](docs/taskgov_web_light.png)
![TaskGov-RS Loopback Web Console — Deep Analytics](docs/taskgov_web_analytics.png)
![TaskGov-RS Loopback Web Console — All-Thread States & Wait Chains](docs/taskgov_web_wait_chains.png)
![TaskGov-RS Loopback Web Console — Windows Services Manager](docs/taskgov_web_services.png)
![TaskGov-RS Interactive Process Inspector & Live OS Actions](docs/taskgov_web_inspector.png)
![TaskGov-RS Live Windows 11 Comparative SOTA Benchmark](docs/taskgov_sota_comparison.png)
![TaskGov-RS v0.3 Hardware Benchmark Summary](docs/taskgov_benchmark_summary.png)
![TaskGov-RS v0.3 Real-World Cargo+FFmpeg & Combined UI+Service GPU-ON Soak](docs/taskgov_realworld_and_soak.png)

## Kiến trúc DDD Modular Monolith 5 Crate & Đột phá Kỹ thuật v1.0

Xem bản đồ kiến trúc đầy đủ, ranh giới 5 Bounded Context và 7 lớp bất biến tự động tại [`ARCHITECTURE.md`](ARCHITECTURE.md). Toàn bộ workspace thực thi ở mức biên dịch `unwrap_used = "deny"`, `expect_used = "deny"`, `panic = "deny"`, `dbg_macro/todo/unimplemented = "deny"` (`clippy.toml` TigerStyle) và cổng CI buộc **100% tệp Rust (`127/127`, tối đa `735 LOC`) và Web Console (`15/15`, tối đa `706 LOC`) đều `<= 750 LOC`** (0 God-file).

- **`crates/taskgov-sys`** (biên `unsafe` cô lập duy nhất, RAII 100% trên mọi `HANDLE` / `SC_HANDLE` / `HWCT` / `PDH_HQUERY` / `HWINEVENTHOOK` / `SECURITY_DESCRIPTOR`):
  - **Independent Multi-Resource Ownership & Faithful Restoration (`actuator.rs`, `process_qos.rs`)**: Đọc/ghi/khôi phục nguyên trạng 6 thuộc tính OS qua `VerifiedProcessHandle` chống PID-reuse TOCTOU: `PriorityClass`, `SetProcessDefaultCpuSets` (theo đúng hợp đồng `ERROR_INSUFFICIENT_BUFFER`), `SetProcessAffinityMask`, `ProcessPowerThrottling` (giữ nguyên EcoQoS/HighQoS/Default gốc cho các bit được hỗ trợ), `ProcessMemoryPriority`, và `ProcessIoPriority` (`NtQuery/SetInformationProcess(0x21)` — từ chối rõ ràng giá trị kernel không xác định thay vì ép về `Normal`). Khôi phục chọn lọc theo mặt nạ độc lập `ResourceRestoreMask` (`priority`, `cores`, `power_throttling`, `memory_priority`, `io_priority`) để mọi quy tắc (kể cả `eco_qos = "default"`) chỉ hoàn nguyên đúng tài nguyên đã chạm mà không ghi đè thay đổi của ứng dụng trên các tài nguyên khác.
  - **Bounded Event-Driven Foreground Hook (`win_event.rs`)**: `ForegroundEventWatcher` dùng `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` chế độ `WINEVENT_OUTOFCONTEXT` với vòng lặp `MsgWaitForMultipleObjectsEx(200 ms)` + cờ hủy độc lập `stop_flag` bảo đảm thoát hữu hạn khi khởi động quá hạn (`<= 3.2 s`) hoặc `Drop` (`~215 ms` cộng jitter lịch chạy ngay cả khi `PostThreadMessageW(WM_QUIT)` thất bại); `query_verified_foreground()` tái xác thực live `(pid, Option<creation_time_100ns>)` (không dùng sentinel `0`) và xóa tường minh khi không còn cửa sổ foreground.
  - **Least-Privilege Dual Named Pipe IPC & Anti-Squatting (`ipc.rs`, `service.rs`)**: Tách biệt pipe quản trị (`\\.\pipe\taskgov-rs-v1`, ACL mặc định LocalSystem/Admin + `FILE_FLAG_FIRST_PIPE_INSTANCE` chống chiếm chỗ pipe) khỏi pipe relay foreground chuyên biệt (`\\.\pipe\taskgov-rs-v1-fg`, SDDL `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;AU)` chỉ cho phép `ping` và `set_foreground_pid`, từ chối tuyệt đối `set_dry_run` và `stop`).
  - **Persistent 32-bit DIB Backbuffer, Pure-Rust Analytical SDF + 4×4 SSAA Bézier Compositor (`native_gui/{aa.rs, brand_vec.rs, gdi.rs, mod.rs}`), Per-Monitor DPI v2, Native `HICON`, Dynamic DWM Chrome, Real `HWND` Probe, & Thread-Safe WCT**: Loại bỏ hoàn toàn cấp phát bitmap kernel mỗi khung hình bằng `PersistentBackBuffer` tái sử dụng (`GdiFlush` đồng bộ sau `BitBlt` và trước khi đổi cỡ), kết xuất hình học khử răng cưa tuyến tính chính xác (`aa.rs` + `brand_vec.rs`, `#![forbid(unsafe_code)]`, 0 `gdiplus.dll`, 0 crate ngoài) cho góc bo, biểu đồ, vùng tô mờ, icon quang học và logo **The Wiii Lab × TaskGov `Neko Peek`**, kết hợp chữ ClearType `Segoe UI Variable` / `Cascadia Mono`, Per-Monitor DPI v2 (`WM_DPICHANGED`, `WM_GETMINMAXINFO`), con trỏ tương tác `IDC_HAND` + `WM_MOUSELEAVE`, icon thanh tác vụ 32-bit `CreateIconIndirect` (mặt nạ AND 1-bpp khởi tạo đầy đủ), và cố định **`24 -> 24 (+0)`** đối tượng GDI trên mọi màn hình.
  - **Zero-`shell32.dll` Native `.exe` Icon Extraction, Per-Logical-Core CPU, Safe Explorer Reveal, & `IsProcessCritical` Verified Terminate (`app_meta.rs`, `native_gui/app_icons.rs`)**: Đọc tải từng luồng logic qua `NtQuerySystemInformation(SystemProcessorPerformanceInformation = 8)` và uptime qua `GetTickCount64`; chiết xuất icon `.exe` thật bằng `user32.dll::PrivateExtractIconsW` + `GetObjectW(BITMAP)` + 2 `BITMAPINFO` độc lập + resample song tuyến tính premultiplied (0 nạp `shell32.dll`, 0 rò GDI, cache FIFO giới hạn `<= 64` mục); đọc PE `FileDescription` an toàn không UB qua kiểm tra biên con trỏ `slice_within_buf` & giải mã `u16::from_le_bytes`; mở thư mục chỉ chấp nhận đường dẫn ổ đĩa cục bộ nghiêm ngặt (chặn UNC/`\\?\UNC\`/`\\?\Volume{`/ký tự điều khiển trước & sau `canonicalize`) qua `%SystemRoot%\explorer.exe` từ `GetWindowsDirectoryW`; và kết thúc tiến trình qua `VerifiedProcessHandle` kèm rào chắn `IsProcessCritical` chống BSOD `0xEF CRITICAL_PROCESS_DIED` + bảo vệ `pid <= 4`, tự thân, `creation_time <= 0`, và `Realtime`.
  - **Unified Topology Partitioner (`HybridPE` + `UniformSmtReserve`)**, **Power Plan (`power_plan.rs`)**, **High-Res Sensing (`HighResTimer`, `QpcClock`, `NamedMutex`)**, **Zero-Syscall All-Thread States (`process.rs`)**, **Zero-Alloc Per-PID GPU/VRAM & Per-Engine Breakdown (`gpu.rs`)**, **RAII Startup Apps & `StartupApproved` (`startup.rs`)**, **RAII Windows SCM Services Manager (`services_enum.rs`)**, và **Verified Affinity + On-Demand `dbghelp.dll` MiniDump (`proc_actions.rs`)**: Đếm trực tiếp 6 trạng thái luồng/vòng đợi nhân NT (`Running`, `Ready`, `Sync/IPC Wait`, `Timer Sleep`, `I/O & Page`, `Suspended`) ngay trong buffer `NtQuerySystemInformation` với 0 syscall phụ và tối ưu cấp phát `nt_scratch` chặt (`return_len + 64 KiB`); phân tích chuỗi PDH GPU UTF-16 không cấp phát ra `% GPU`, `Dedicated/Shared VRAM` từng PID và tải từng engine (`3D`, `Copy`, `VideoDecode`, `Compute`); đọc/bật-tắt Startup Apps (`HKCU\Run`, `HKLM\Run`, `WOW6432Node`, Startup folders + `StartupApproved`) và quản lý dịch vụ Windows SCM có danh sách bảo vệ dịch vụ nhân; tạo MiniDump nạp động `dbghelp.dll` rồi `FreeLibrary` ngay (0 B RAM tĩnh).
- **`crates/taskgov-core`** (`#![forbid(unsafe_code)]`):
  - **Zero-Syscall CPU-Bounded Voluntary-Wait `WinLAVD v3` (`lavd.rs`)**: Lấy cảm hứng từ `scx_lavd` (Changwoo Min, Linux `sched_ext` 2024–2026), giải quyết hai bài toán thực tế trên Windows 11 userspace: (1) *involuntary preemption thrashing* qua `wait_signal = 0.70 * sync_wait_ratio + 0.30 * waiting_ratio` với dốc bão hòa `((wait_signal - 0.12)/0.28).clamp(0,1)`, và (2) *oversized thread-pool condvar spoofing* phát hiện từ đo trực tiếp `ffmpeg.exe` (`libx264` 33–51 luồng đốt 52–99% CPU nhưng ~60% luồng pool đỗ trên condvar) qua hệ số suy giảm bão hòa `hog_attenuation = ((50.0 - cpu_percent)/15.0).clamp(0,1)` cùng trần `cpu_percent <= 40.0` cho nhóm `LatencyCritical` — giữ **0 syscall phụ**.
  - **Bounded Conformal PID Heuristic + Anytime-Valid Betting e-CUSUM (`conformal.rs`)**:
    - *Bounded Conformal PID Heuristic* (lấy cảm hứng từ Angelopoulos, Candès & Tibshirani, NeurIPS'23/24): kết hợp bộ dự báo xu hướng `D`, bù phân vị giới hạn `P`, và tích phân tiếp tuyến bão hòa chuẩn hóa theo dung lượng cửa sổ `I` (`W=32`) cùng đường bao cực đại với phân vị thực nghiệm — là heuristic điều khiển hữu hạn nhằm phản hồi trơn không windup (không tuyên bố định lý bao phủ tiệm cận không giới hạn của bài báo gốc).
    - *Betting e-CUSUM e-detector* (Shin, Ramdas & Rinaldo, NEJSDS'24; Waudby-Smith & Ramdas, JRSS-B'24): dùng e-value có điều kiện dự báo được $e_t = 1 + \lambda(X_t - \mu_0) > 0$ thỏa $\mathbb{E}[e_t \mid \mathcal{F}_{t-1}] \le 1$ dưới giả thuyết biên $\mathbb{E}[X_t \mid \mathcal{F}_{t-1}] \le \mu_0$ (khớp chính xác $\mu_0 = \text{budget} / B_{\max}$ với mọi `budget >= 0.4 ms`), với thống kê $M_t = \min(10^4, \max(1, M_{t-1}) \cdot e_t) \ge 0$ bảo đảm chặn dưới Average Run Length không tiệm cận $\mathbb{E}_\infty[N^*] \ge 100$ tick yên tĩnh (kiểm chứng Monte-Carlo 600 luồng giả thuyết biên đạt `emp_arl >= 100.0`).
  - **Control-Plane Telemetry Split (`collector.rs`)**: Tắt `include_network` (`GetIfTable2`) trong preset vòng kín không đầu `governor_with_restraints`, đồng thời cung cấp `SampleOptions::governor_diagnostic` giữ `include_network = true` cho `wtm watch` và `wtm tui`.
- **`crates/taskgov-policy`** (`#![forbid(unsafe_code)]`):
  - **Typestate FSM (`ProcessGovState`) + Independent `ResourceOwnership` + Urgency-Tiered Backoff (`engine.rs`, `fsm.rs`, `config.rs`)**: Từ chối `PriorityTarget::Realtime` trong cấu hình tự động/luật tĩnh; bảo vệ tiến trình `Realtime` (`base_priority >= 24`) khỏi cả ProBalance lẫn hạ mức ưu tiên / `EcoQosTarget::Default` từ luật tĩnh, đồng thời giải phóng CPU pool/QoS mà không hạ mức ưu tiên khi tiến trình đang bị kìm hãm được nâng lên `Realtime` từ bên ngoài (và tự giải phóng 0-syscall nếu chỉ chạm priority); lưu thang khẩn cấp bảo vệ `0..=4` để `ForegroundWindow`/`WctBlocker` lập tức phá backoff sinh ra từ `LavdLatencyCritical`.
  - **End-to-End Zero-TOCTOU Live Operator Controls (`manual.rs`, `executor.rs`, `actuator.rs`)**: Cung cấp 4 hành động tương tác trực tiếp trên từng tiến trình (`Restrain` hạ `BelowNormal` + `EcoQoS`, `Restore` hoàn nguyên bảo toàn nâng cấp `Realtime` ngoài theo `B02`, `Trim` cắt working set đo trực tiếp `rss_before_bytes -> rss_after_bytes`, và `Terminate` 2 bước xác nhận) với `execute_manual_action_verified` neo cứng `expected_creation_time_100ns` xuyên suốt từ click UI tới kernel handle (chống tái chế PID giữa 2 nhịp làm mới), kết hợp rào chắn `IsProcessCritical` chống BSOD, bảo vệ tiến trình nhân (`pid <= 4`), tự thân, `Realtime` (`base_priority >= 24` lẫn xác thực trực tiếp trên kernel handle), và dịch vụ hệ thống thiết yếu; mọi ràng buộc thủ công được theo dõi độc lập và tự động hoàn nguyên 100% qua `restore_all()` / `Drop` kể cả khi thoát bằng `Ctrl-C`.
  - **Dual Formal BFS Verification & 5,000-Tick DST**:
    - **Single-FSM BFS (`formal_fsm_model_check.rs`)**: Duyệt `124` trạng thái / `1,754` chuyển tiếp qua `7` bất biến `I1`–`I7` (**0 phản ví dụ**, `level_mismatches=0`, `preview_os_restores=0`, `fresh_protection_breaks=40`).
    - **Bounded-Depth Composition BFS (`formal_composition_model_check/`, `depth <= 8`)**: Duyệt trực tiếp trên `GovernorEngine` thật qua **`246` trạng thái / `4,577` chuyển tiếp** trên 3 hồ sơ (`StaticThrottle+ProBalance`, `ProBalance+WinLAVD+ExternalRealtime`, `StaticEcoDefaultOnly`), mô hình hóa độc lập cả 5 tài nguyên OS và áp `RestoreProcess` theo đúng `restore_mask` (`C1`–`C6`, `partial_rollback=41`, `composed=21`, `lavd=92`, `rt_release=92`, `eco_default=8`, **0 phản ví dụ** trong không gian mô hình và độ sâu đã duyệt).
    - **5,000-Tick Bit-Exact Virtual-Clock DST (`dst_governor_sim.rs`, digest `0x6c9f7aff5c8b6f36`)**: `1,242` quyết định, `524` enforced, `42` uPIP, `10` deadlocks, `13` refault backoffs, `17/17` power switches/restores.
- **`crates/taskgov-cli`** (`#![forbid(unsafe_code)]`, binary `wtm`, `0` `.unwrap()`/`.expect()` production):
  - **Living Telemetry & Direct-Manipulation Tri-Interface, OKLCH Dual-Polarity Palette, Bilingual VI/EN, Closed-Form Spring Physics & Zero-Clone Cached Service IPC (`service_host.rs`, `service_ipc.rs`, `gui/`, `web/`, `tui/`, `uninstall.rs`)**:
    - **Zero-Clone Revision-Keyed IPC Cache & Safe Manual Action Dispatch (`service_ipc.rs`, `service_host.rs`)**: Khung `"tui_state"` tuần tự hóa trực tiếp qua góc nhìn mượn `ServiceTuiStateRef<'a>` theo khóa `(state_rev, tick_count, dry_run)` tự vô hiệu hóa tức thì sau mọi thao tác thủ công hoặc `restore_all`; lệnh `"process_action"` chỉ khả dụng trên pipe quản trị (bị chặn tuyệt đối trên `<pipe>-fg`), gắn `req_id` + cơ chế dọn slot khi quá hạn và `ClearPendingManualGuard` RAII khi thoát luồng.
    - **`wtm gui`** (`crates/taskgov-cli/src/gui/`): Ứng dụng desktop gốc Win32 HiDPI v2 phẳng không viền 3D với **thanh bên studio thu gọn chuẩn Linear/Radix (`sidebar.rs` + `sidebar_pulse.rs`, `236 px ↔ 64 px`)**, **Command Palette `0 ms` (`Ctrl+K`, `palette_modal.rs`)** có lớp phủ scrim tuyến tính `FillRectAlpha` tìm nhanh theo điểm tiền tố/chuỗi con trên cả 9 trang, 6 lệnh hệ thống và tiến trình sống, ô tìm nhanh toàn cục (`/` trên mọi màn hình), phân nhóm `Giám sát` / `Hệ thống`, thẻ `Nhịp điều phối` trực tiếp, và dock `The Wiii Lab`, gồm **9 màn hình đầy đủ** (`Tiến trình` 6 cột có bố cục nén tự động, `Hiệu năng` kèm dải tải từng luồng CPU & phân tách GPU Engine, `Thống kê` chuyên sâu, **`Vòng đợi`** hiển thị toàn bộ trạng thái luồng & chuỗi chờ WCT trực tiếp + đặt CPU Affinity, **`Khởi động`** bật/tắt `StartupApproved`, **`Dịch vụ`** quản lý SCM, `Hoạt động`, `Cổng mạng`, `Chẩn đoán`) với chế độ **Gom cụm** mặc định + **Phẳng** + **Cây**, icon `.exe` thật + tên thân thiện, bảng màu **OKLCH Sáng/Tối (WCAG 2.2 AA)**, song ngữ **Việt/Anh**, và **Inspector trực tiếp** neo `ProcessIdentity` (hiển thị `% GPU` / Dedicated & Shared VRAM từng tiến trình, kèm **End Process Tree** nhân quả & **MiniDump**) — đạt **`0.285%` CPU kết hợp**, **`17.88 MiB` RSS ở 125% HiDPI** (tổng `Svc+GUI = 32.83 MiB < 35 MiB`, cắt **`-2.08 MiB`** so với v0.8 dù thêm 3 màn hình, Per-PID GPU & Command Palette `Ctrl+K`), **`24 -> 24 (+0)`** GDI cố định.
    - **`wtm web`** (`crates/taskgov-cli/src/web/` + 15 tệp mô-đun ngoại tuyến `crates/taskgov-cli/src/web/assets/`, tối đa `706 LOC` thay cho God-file `5,029 LOC`, hỗ trợ nạp nóng phát triển opt-in `TASKGOV_WEB_DIR` khóa chống path traversal bằng `canonicalize().starts_with()`): Máy chủ HTTP cục bộ **0 crate ngoài** chỉ lắng nghe loopback (`127.0.0.1` / `[::1]`, thoát sạch `Ctrl-C` chạy `Drop` hoàn nguyên OS, chống DNS-rebinding `Host`, chống CSRF `Origin`/`Sec-Fetch-Site`, kiểm tra chặt MIME `application/json`, từ chối `400 Bad Request` mọi chuỗi `creation_time_str` rỗng/sai kiểu, giới hạn yêu cầu `<= 8 KiB` / timeout `2 s`, **CSP nghiêm ngặt tuyệt đối `script-src 'self'; style-src 'self'; require-trusted-types-for 'script'` + `COOP`/`CORP`/`Permissions-Policy`, `0` `'unsafe-inline'`, `0` XSS sink**) với đầy đủ 9 màn hình, **Command Palette `Ctrl+K`** (`<dialog id="cmd-dialog" closedby="any">`, `palette.js`), **8/8 unit test `node --test`** trên `domain.js` thuần, API mở rộng (`GET /api/wait-chain`, `GET/POST /api/startup`, `GET /api/services`, `POST /api/service-action`, `POST /api/set-affinity`, `GET /api/icon?pid=...&ct=...`, `POST /api/open-location`, `POST /api/process-action`), đối soát DOM bảng bằng `rowCache` (`moveBefore()` + khôi phục focus fallback), thanh bên studio thu gọn `236px ↔ 64px`, phím tắt (`Ctrl+K`, `/`, `1`–`9`, `p`, `t`, `l`), và **Modern Web Guidance** (`light-dark(oklch(...))`, `<input type="checkbox" switch>`, `role="tablist"`, View Transitions, `<dialog closedby="any">`, `@container` `390px` 0 tràn ngang).
    - **`wtm tui`** (`crates/taskgov-cli/src/tui/`) & **`wtm uninstall`** (`uninstall.rs`): Giao diện terminal 4 tab `ratatui` với `TerminalGuard` RAII không `.expect()`, cùng trình gỡ cài đặt sạch theo chuẩn Windows Installed Apps.
  - CLI mô-đun (`cli_args.rs` đóng hộp `Box<...>` giữ khung ngăn xếp gọn trên debug Windows, `commands.rs`, `commands_govern.rs`), **Session-1→Session-0 Foreground Relay (`wtm service relay`)**, **Local MCP JSON-RPC 2.0**, và **bộ benchmark phần cứng 6 suite AB/BA**.
- **`crates/taskgov-setup`** & **`tools/build_msi.ps1`** (3 định dạng phân phối Windows 10/11 x64: **`TaskGovSetup.exe` `424.0 KiB`** bản mỏng, **`TaskGov-Setup-Offline-x64.exe` `2.55 MiB`** ngoại tuyến đơn tệp nhúng `wtm.exe` nén `ntdll!RtlCompressBuffer(XPRESS_HUFF)` + xác thực SHA-256 lúc biên dịch và `--verify-embedded` chống binary-planting trong thư mục Downloads, và **`TaskGov-v1.0.0-x64.msi` `1.82 MiB`** chuẩn Windows Installer 5.0 x64 đóng gói 100% bằng `makecab.exe` LZX:21 + `WindowsInstaller.Installer` COM với `PageCount=500 / WordCount=10` cài đặt per-user không cần UAC, hỗ trợ `msiexec /i ... /qn`, tự động đăng ký User `PATH`, lối tắt có icon `branding/taskgov.ico`, tự khởi động dịch vụ nền và gỡ sạch qua `msiexec /x`; giữ nguyên `#[forbid(unsafe_code)]` trên `i18n.rs` + `installer.rs` + `ps_helpers.rs` + `scripts.rs`):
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
- So với `Baseline`: giảm `p99` **`-98.9%` (`91.4×`, `61.23 -> 0.67 ms`)**, giảm `MAX` **`-98.6%` (`64.47 -> 0.87 ms`)**, cắt jank `331 -> 0`.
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

| Cấu hình chạy đồng thời (120 s, GPU PDH ON, `target/release/wtm.exe`) | Chế độ gắn UI | CPU kết hợp (`Svc + UI`) | Peak RSS kết hợp (`Svc + UI`) | App Handle Leak (`File/Proc/Mutant/Key/Pcw/ALPC`) | UI Handles (`start -> end`) | GDI Objects (`start -> end`) | Kết luận KPI (`<1%`, `<35 MiB`, `0` leak) |
|---|---|---:|---:|---:|---:|---:|---|
| `wtm service` + `wtm tui` (`ratatui`) | `service_ipc` | **`0.200%`** (`0.138% + 0.061%`) | **`26.21 MiB`** (`15.14 + 11.07`) | **`0`** (`2nd-half delta = 0`) | **`108 -> 108 (0)`** | `n/a` | **PASS ALL** *(GPU 5.8%)* |
| `wtm service` + `wtm gui` (v1.0 9-View + `Ctrl+K` Palette + 125% HiDPI + Per-PID GPU/VRAM + All-Thread States + Startup + Services) | `service_ipc` | **`0.285%`** (`0.124% + 0.161%`) | **`32.83 MiB`** (`14.95 + 17.88`) | **`0`** (`2nd-half delta = 0`) | **`127 -> 127 (0)`** | **`24 -> 24 (0)`** | **PASS ALL** *(GPU 4.9%, biên **`2.17 MiB`** dưới trần 35 MiB)* |

### So sánh Thực đo SOTA Trực tiếp trên Cùng Máy Windows 11 (`docs/sota_live_comparison.json`, 2026-12-23 — Xem phân tích chuyên sâu tại [`docs/SOTA_TECHNICAL_COMPARISON_2026.md`](docs/SOTA_TECHNICAL_COMPARISON_2026.md))

| Tiêu chí đo | Đối chứng chuẩn ngành | TaskGov-RS v1.0 (thực đo) | Tỉ lệ cải thiện thực tế | Ghi chú trung thực / trần vật lý |
|---|---|---:|---:|---|
| **CPU tĩnh trên cùng máy** | `Taskmgr.exe` Win11 (ổn định 20s sau 10s khởi động): **`4.392%`** | `Svc+GUI` **`0.285%`** / `Svc+TUI` **`0.200%`** | **`15.4×` – `22.0×`** | Đã gồm 9 màn hình (Vòng đợi, Khởi động, Dịch vụ), Command Palette `Ctrl+K`, Per-PID GPU/VRAM, icon `.exe` thật, Gom cụm/Cây, dải từng lõi CPU & Neko Peek |
| **RAM (Peak RSS) trên cùng máy** | `Taskmgr.exe` Win11: **`196.50 MiB`** *(Private `96.88 MiB`)* | `Svc+GUI` **`32.83 MiB`** *(riêng HiDPI GUI **`17.88 MiB`**, `Svc+TUI` **`26.21 MiB`**)* | **`6.0×`** *(gộp GUI)* / **`11.0×`** *(riêng UI)* | Cắt **`-2.08 MiB`** so với v0.8 (`34.91 -> 32.83 MiB`, mở rộng biên dưới 35 MiB lên **`2.17 MiB`**) bằng bỏ `SystemCollector` thừa, chặt `nt_scratch` và tái dùng vector khung hình (0 chiêu `EmptyWorkingSet`) |
| **Số lượng Kernel Handle** | `Taskmgr.exe` Win11: **`1,242 -> 1,240`** | `wtm gui`: **`127 -> 127 (+0)`**, GDI **`24 -> 24 (+0)`** | **`9.8×` ít handle hơn** | 0 rò handle ứng dụng và 0 rò GDI trong suốt 2×120s GPU-ON |
| **Độ trễ đuôi p99 dưới bão hòa 16T** | Bộ lập lịch mặc định Windows 11: **`61.23 ms`** | TaskGov-RS Closed-Loop ACI: **`0.67 ms`** (`0` jank) | **`91.4×` thấp hơn** | Suite 1 AB/BA 4 lượt (`docs/bench_final_results.json`) |
| **Bộ cài Windows phổ quát** | Bộ cài Electron/Chromium tham chiếu (~`80–150 MiB`, mốc `110 MiB`) | Thin EXE **`424.0 KiB`**, Offline EXE **`2.55 MiB`**, Native MSI **`1.82 MiB`** | **`43.1×` – `265.7×` nhỏ hơn** | 0 WebView2/Electron, 0 VBScript; Offline EXE kiểm chứng `--verify-embedded`; MSI kiểm chứng `msiexec /a` khớp SHA-256 |
| **Thu thập 4 Hz (`wtm watch`)** | Trước tối ưu (`250 ms` × 15 tick): `0.259%` CPU / `10.3 MiB` | Sau tối ưu (`with_capacity(384)`): **`0.209%` CPU / `9.2 MiB`** | **`-19.3%` CPU, `-1.1 MiB` RSS** | Đạt sàn hiệu năng Win32 thuần; không phóng đại "100×" so với công cụ C/C++ gốc như System Informer (~`40–100+ MiB`, `0.4–1.5%` CPU) |

- **Lý do kỹ thuật chọn Native Win32 Persistent DIB + Pure-Rust AA (`wtm gui`) + `ratatui` (`wtm tui`) + Loopback `wtm web` thay cho `eframe`/`wgpu` `egui`**: Bảng tổng quan đề bài liệt kê `egui` và mục bàn giao cho phép `egui/TUI` trong khi KPI cứng buộc **`UI + Service < 35 MiB` Peak RSS**. Ngăn xếp đồ họa OpenGL/wgpu (`eframe`) nạp driver GPU thường tiêu thụ riêng `45–90 MiB` RSS vượt trần KPI; cửa sổ Win32 HiDPI `wtm gui` (`17.88 MiB`, Persistent DIB + SDF AA 100% Rust thuần + icon `.exe` qua `PrivateExtractIconsW` không nạp `shell32.dll`) gắn thin-client với `wtm service` GPU-ON (`14.95 MiB`) giữ tổng **`32.83 MiB`** (`< 35 MiB`, **`0.285%` CPU**, **`24 -> 24 (+0)`** GDI cố định), đồng thời `wtm web` cung cấp giao diện trình duyệt cục bộ mô-đun hóa 100% offline không tăng dung lượng dịch vụ.

## Giới hạn Trung thực & Phạm vi Kiểm chứng

1. **Giới hạn phân loại `WinLAVD v3` & độ trễ phát hiện tiến trình mới**: Các dịch vụ tính toán lai đốt `> 40%` CPU toàn máy hoặc có lượng tử dài (`> 3 ms`) và ít luồng chờ (`wait_signal < 0.12`) sẽ bị phân vào `BatchHog` và cần luật tĩnh `exempt_from_probalance = true`. Ngoài ra chu kỳ polling rời rạc (`400–1000 ms`) vẫn có khoảng trễ thoáng qua khi `cargo` sinh loạt tiến trình `rustc.exe` mới (gây 1 mẫu `39.31 ms` ở Suite 6).
2. **Phạm vi cài đặt Windows SCM Session-0 thực tế**: Kiến trúc 2 pipe (`admin` + `-fg` SDDL `AU=GRGW`), anti-squatting `FILE_FLAG_FIRST_PIPE_INSTANCE`, tái xác thực `creation_time_100ns`, và `ForegroundEventWatcher` đã được kiểm thử thực thi live qua Named Pipe ở chế độ `--console`; chạy đăng ký/khởi chạy native SCM Session-0 dưới `LocalSystem` cần quyền Administrator — dùng kịch bản sẵn sàng `tools/verify_scm_session0.ps1` trong PowerShell nâng quyền để xác minh trực tiếp.
3. **Phần cứng Hybrid P/E thật**: Bộ phân vùng `HybridPE` đã được kiểm thử đơn vị trên mô hình topology giả lập; toàn bộ số đo phần cứng 6 suite thực hiện trên CPU đồng nhất 4C/8T (`UniformSmtReserve`) với 4 lượt AB/BA (mẫu mô tả, chưa đủ rộng để suy diễn khái quát liên máy).
4. **Phạm vi Composition BFS & tiêm lỗi kernel thật**: Composition BFS duyệt trong độ sâu hữu hạn `depth <= 8` trên 3 hồ sơ chính sách cố định (`246` trạng thái / `4,577` chuyển tiếp) và không thay thế kiểm thử tiêm lỗi kernel Win32 thật giữa chừng một batch gọi API cho `PartialRollbackFailed`.
5. **Phạm vi soak 2×120 giây vs vận hành 24/7 thực tế**: Cả hai pha soak GPU-ON (`Svc+TUI` và `Svc+GUI`) chạy liên tục 120 giây ở Dry-Run kèm cú nổ tải 16 luồng (tổng handle dịch vụ dao động `+1` trong nửa đầu `141->142` / `142->143` do worker threadpool `ntdll!TpWorkerFactory`, nửa sau `+0` và 0 rò toàn bộ handle ứng dụng `File/Process/Mutant/Key/PcwObject/ALPC/IoCompletion/Semaphore`); kiểm chứng ổn định 24 giờ+ ở chế độ Enforce thực tế vẫn cần chạy trường diễn riêng.

## Cài đặt Nhanh, Đóng gói & Cổng Xác minh Tất định

```powershell
# 0. Cài đặt nhanh 1 lệnh trên Windows (tải HTTPS + kiểm tra SHA-256 từ GitHub Releases, 0 VBScript)
irm https://raw.githubusercontent.com/linhlinhlin/taskgov-rs/main/tools/install.ps1 | iex

# Hoặc đóng gói đủ 3 bộ cài phổ quát cục bộ (Thin EXE + Offline Single-File EXE + Native Windows Installer MSI + SHA256SUMS.txt)
powershell -NoProfile -ExecutionPolicy Bypass -File .\tools\package_release.ps1 -Profile release -Version 1.0.0
# Cài trực tiếp trên bất kỳ máy Windows 10/11 x64 nào (không cần Internet):
#   - Nhấp đúp: dist\TaskGov-v1.0.0-win64\TaskGov-Setup-Offline-x64.exe (2.55 MiB, tự kiểm tra SHA-256)
#   - Hoặc MSI: msiexec /i dist\TaskGov-v1.0.0-win64\TaskGov-v1.0.0-x64.msi /qn (1.82 MiB, per-user 0 UAC)
# Hoặc gỡ cài đặt sạch mọi lúc:
wtm uninstall

# 1. Cổng xác minh cục bộ 6 tầng (rustfmt --check + Clippy -D warnings TigerStyle + node --check & 8/8 JS domain tests + 114 Rust tests gồm <=750 LOC / 0-XSS / Rust<->Web Wire Contract / 246-state Composition BFS / 124-state FSM BFS / 5000-tick DST / Live OS Actions + release-fast)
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
