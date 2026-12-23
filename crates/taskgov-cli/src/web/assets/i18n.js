// Bilingual Vietnamese / English localization dictionary and action formatters.

import { fmtMib } from './domain.js';

export const DICT = {
  vi: {
    nav_section_monitor: 'Giám sát', nav_section_system: 'Hệ thống',
    sidebar_search: 'Lệnh & tiến trình...', sidebar_pulse_title: 'Nhịp điều phối',
    sidebar_svc_short: 'Dịch vụ 24/7', sidebar_local_short: 'Độc lập',
    sidebar_collapse: 'Thu gọn thanh bên', sidebar_expand: 'Mở rộng thanh bên',
    sidebar_toggle_theme: 'Đổi giao diện Sáng / Tối', sidebar_switch_lang: 'Chuyển ngôn ngữ Việt / Anh',
    pulse_lat: (q, b) => `Độ trễ q̂: ${q} / ${b} ms`,
    pulse_mode: (en, n) => `${en ? 'Bảo vệ' : 'Quan sát'} · ${n} kìm hãm`,
    pulse_foot: (m, p) => `Web ${m} MiB · ${p} tác vụ`,
    nav_processes: 'Tiến trình', nav_performance: 'Hiệu năng', nav_analytics: 'Thống kê',
    nav_wait_chains: 'Vòng đợi', nav_startup: 'Khởi động', nav_services: 'Dịch vụ',
    nav_activity: 'Hoạt động', nav_ports: 'Cổng mạng', nav_diagnostics: 'Chẩn đoán',
    cmd_placeholder: 'Chuyển nhanh trang, chạy lệnh, hoặc mở chi tiết tiến trình…',
    cmd_hint_nav: '↑↓ Di chuyển · Enter Thực thi · Esc Đóng',
    cmd_empty: 'Không tìm thấy trang, lệnh hay tiến trình phù hợp.',
    cmd_group_view: 'Trang', cmd_group_action: 'Lệnh', cmd_group_proc: 'Chi tiết',
    cmd_toggle_mode: 'Bật / Tắt chế độ Bảo vệ nền',
    cmd_restore_all: 'Khôi phục toàn bộ ưu tiên mặc định',
    cmd_toggle_pause: 'Tạm dừng / Tiếp tục cập nhật trực tiếp',
    cmd_toggle_theme: 'Đổi giao diện Sáng / Tối',
    cmd_toggle_lang: 'Chuyển ngôn ngữ Tiếng Việt / English',
    cmd_open_welcome: 'Mở hướng dẫn chào mừng TaskGov',
    wait_states_title: 'Toàn bộ trạng thái luồng & vòng đợi nhân Windows',
    wait_proc_list: 'Tiến trình theo hàng đợi khóa / luồng',
    wait_chains_heading: 'Chuỗi chờ khóa trực tiếp (Windows Wait Chain Traversal)',
    wait_col_state: 'Trạng thái', wait_col_reason: 'Lý do chờ (KWAIT_REASON)',
    wait_none: 'Không phát hiện luồng bị chặn chéo hay deadlock.',
    st_running: 'Đang chạy', st_ready: 'Sẵn sàng', st_sync_wait: 'Chờ khóa/IPC',
    st_delay: 'Ngủ/Hẹn giờ', st_io_wait: 'Chờ I/O', st_suspended: 'Tạm treo',
    startup_col_loc: 'Vị trí', startup_col_impact: 'Ảnh hưởng',
    startup_enabled: 'Đang bật', startup_disabled: 'Đã tắt',
    svc_running: 'Đang chạy', svc_stopped: 'Đã dừng', svc_protected: 'Bảo vệ',
    svc_start: 'Chạy', svc_stop: 'Dừng', svc_restart: 'Khởi động lại',
    svc_col_name: 'Dịch vụ', svc_col_desc: 'Tên hiển thị', svc_col_actions: 'Điều khiển',
    act_end_tree: 'Kết thúc cây', act_dump: 'Xuất Dump',
    inspect_tab_overview: 'Tổng quan & Handle', inspect_tab_wait: 'Vòng đợi & Affinity',
    apply_affinity: 'Áp dụng Affinity',
    action_terminated_tree: (n, p) => `Đã kết thúc cây tiến trình ${n} (PID ${p})`,
    action_dump_ok: (n, d) => `Đã tạo tệp dump cho ${n}: ${d}`,
    conn_connecting: 'Đang kết nối…', conn_service: 'Dịch vụ nền đang chạy',
    conn_disconnected: 'Mất kết nối dịch vụ', conn_standalone: 'Chế độ độc lập',
    theme_light: 'Sáng', theme_dark: 'Tối', lang_code: 'VI', welcome_guide: 'Hướng dẫn nhanh',
    restore_defaults: 'Khôi phục mặc định', pause: 'Tạm dừng', resume: 'Tiếp tục',
    enable_protection: 'Bật bảo vệ', pause_protection: 'Tạm tắt bảo vệ',
    active_window: 'Cửa sổ đang dùng',
    metric_cpu: 'CPU', metric_memory: 'Bộ nhớ', metric_gpu: 'GPU', metric_response: 'Độ trễ phản hồi',
    metric_disk: 'Ổ đĩa', metric_network: 'Mạng', unavailable: 'Không có',
    resp_tooltip: 'Cận trên độ trễ điều phối nhân Windows so với ngưỡng phản hồi mục tiêu',
    filter_placeholder: 'Lọc theo tên tiến trình hoặc PID (nhấn /)', clear: 'Xóa', sort_lbl: 'Sắp xếp',
    col_process: 'Tiến trình', col_pid: 'PID', col_cpu: 'CPU', col_memory: 'Bộ nhớ',
    col_disk: 'Ổ đĩa', col_status: 'Trạng thái', inspect: 'Chi tiết',
    badge_high_load: 'Tải cao', badge_active: 'Đang dùng', badge_restrained: 'Đang kìm hãm',
    act_restrain: 'Hạ ưu tiên', act_restore: 'Khôi phục', act_trim: 'Thu gọn RAM',
    act_open_folder: 'Mở thư mục', act_end_task: 'Kết thúc tác vụ',
    act_confirm_end: 'Xác nhận kết thúc?', act_cancel: 'Hủy',
    mode_grouped: 'Gom cụm', mode_flat: 'Phẳng', mode_tree: 'Cây',
    cat_all: 'Tất cả', cat_apps: 'Ứng dụng', cat_bg: 'Nền & Hệ thống', cat_high: 'Tải cao',
    perf_per_core_title: 'Tải trực tiếp từng luồng CPU',
    perf_core_meta: (pk, n) => `Đỉnh lõi ${pk}%  •  ${n} luồng logic`,
    analytics_uptime: 'Thời gian hoạt động', analytics_cpu_stats: 'CPU trung bình / đỉnh',
    analytics_latency_pct: 'Độ trễ p50 / p95 / p99', analytics_interventions: 'Can thiệp & giải phóng',
    analytics_mem_comp: 'Phân bổ bộ nhớ vật lý', analytics_mem_active: 'Ứng dụng đang chạy',
    analytics_mem_standby: 'Nền & Hệ thống', analytics_mem_free: 'Còn trống',
    analytics_top_cpu: 'Top 5 ứng dụng dùng CPU', analytics_top_mem: 'Top 5 ứng dụng dùng RAM',
    action_terminated: (n, p) => `Đã kết thúc tác vụ ${n} (PID ${p})`,
    action_folder_ok: 'Đã mở thư mục chứa tệp thực thi trong Windows Explorer',
    action_folder_none: 'Không thể truy cập đường dẫn tệp thực thi của tiến trình này',
    reconcile_groups: (g, p) => `${g} nhóm / ${p} tiến trình`,
    inspect_cpu_trend: 'Xu hướng CPU trực tiếp',
    action_protected: 'Đã từ chối an toàn: tiến trình hệ thống/Realtime được bảo vệ',
    action_denied: 'Từ chối truy cập — tiến trình yêu cầu quyền Quản trị hoặc được Windows bảo vệ',
    action_not_found: 'Tiến trình đã thoát khỏi danh sách trực tiếp',
    action_restrained: (n, p) => `Đã hạ ưu tiên & bật EcoQoS cho ${n} (PID ${p})`,
    action_restored: (n, p) => `Đã khôi phục ưu tiên ban đầu cho ${n} (PID ${p})`,
    action_trimmed: (n, p, saved, after) => `Đã thu gọn ${n} (PID ${p}): giải phóng ${saved} -> ${after}`,
    show_fewer: 'Thu gọn', show_more: (n) => `Xem thêm (${n} tiến trình)`,
    reconcile_match: (a, b) => `${a} khớp / ${b} tiến trình`,
    reconcile_shown: (a, b) => `Hiển thị ${a} / ${b} tiến trình`,
    cpu_sub: (p, t) => `${p} tiến trình, ${t} luồng`,
    ram_sub: (u, t) => `Đang dùng ${u} GB / ${t} GB`,
    gpu_sub: (m) => `${m} MiB bộ nhớ đồ họa`, no_gpu_counter: 'Chưa phát hiện bộ đếm GPU',
    disk_sub: (r, w) => `Đọc ${r}   Ghi ${w}`, net_sub: (d, u) => `Tải xuống ${d}   Tải lên ${u}`,
    activity_empty_title: 'Chưa có tác động bảo vệ nào được ghi nhận',
    activity_empty_desc: 'Tải hệ thống đang nằm gọn trong ngưỡng độ trễ mục tiêu.',
    outcome_applied: 'Đã áp dụng', outcome_preview: 'Xem trước', outcome_observed: 'Quan sát',
    outcome_denied: 'Giới hạn quyền', outcome_exited: 'Đã thoát', outcome_failed: 'Thất bại', outcome_skipped: 'Bỏ qua',
    system_lbl: 'Hệ thống',
    listening_only: 'Chỉ cổng đang nghe', all_endpoints: 'Tất cả kết nối', refresh: 'Làm mới',
    ports_loading: 'Đang tải danh sách cổng mạng…',
    ports_meta: (a, b) => `Hiển thị ${a} / ${b} cổng mạng`,
    port_proto: 'Giao thức', port_local: 'Địa chỉ cục bộ', port_remote: 'Địa chỉ đích', port_state: 'Trạng thái',
    diag_gate_title: 'Cổng độ trễ Conformal',
    diag_qhat: (q, b) => `q_hat ${q} ms / ngưỡng ${b} ms`,
    diag_foot: (c, u, d) => `e-CUSUM ${c}   Chặn uPIP ${u}   Khóa chết ${d}`,
    diag_conn: 'Kết nối', diag_conn_ipc: 'Client mỏng qua Named Pipe IPC', diag_conn_standalone: 'Bộ thu thập cục bộ độc lập',
    diag_svc_overhead: 'Tải dịch vụ nền', diag_web_footprint: 'Tài nguyên bảng web',
    diag_restrained: 'Tiến trình điều tiết', diag_topo: 'Cấu trúc lõi CPU',
    diag_svc_handles: (m, h) => `${m} MiB RSS   ${h} handle dịch vụ`,
    diag_restraints_val: (e, a) => `${e} đang áp dụng   ${a} đang theo dõi`,
    diag_cores_val: (n, m) => `${n} luồng logic (${m})`,
    welcome_title_1: 'Chào mừng đến với TaskGov',
    welcome_desc_1: 'Giữ cửa sổ bạn đang làm việc luôn mượt mà khi tác vụ nền như biên dịch, xuất video hay cập nhật chiếm trọn CPU — và tự động khôi phục nguyên trạng khi thoát.',
    fact_processor: 'Bộ xử lý', fact_memory: 'Bộ nhớ', fact_engine: 'Động cơ',
    fact_cores: (n) => `${n} luồng xử lý`, fact_svc_ok: 'Dịch vụ đã kết nối', fact_standalone: 'Sẵn sàng (độc lập)',
    welcome_title_2: 'Chọn cách TaskGov hoạt động',
    welcome_desc_2: 'Bạn có thể chuyển chế độ hoặc khôi phục ưu tiên mặc định bất cứ lúc nào.',
    setup_prot_title: 'Bảo vệ tiến trình nền',
    setup_prot_desc: 'Tự động hạ ưu tiên tác vụ nền nặng khi ứng dụng đang mở cần CPU.',
    mode_protect: 'Đang bảo vệ', mode_observe: 'Chỉ quan sát',
    setup_svc_title: 'Dịch vụ chạy nền 24/7',
    setup_svc_ok: 'Đã kết nối với dịch vụ nền cục bộ.',
    setup_svc_standalone: 'Đang chạy trực tiếp trong phiên này. Cài dịch vụ để chạy tự động 24/7.',
    chip_svc_active: 'Đang hoạt động', chip_standalone: 'Độc lập',
    skip: 'Bỏ qua', back: 'Quay lại', continue_btn: 'Tiếp tục', open_taskgov: 'Mở TaskGov',
    close: 'Đóng', kernel_handles: 'Phân bổ handle nhân hệ điều hành',
    inspect_loading: 'Đang tải thông tin tiến trình…',
    inspect_protected: 'Tiến trình hệ thống hoặc được bảo vệ',
    inspect_exited: 'Tiến trình đã thoát hoặc không thể truy cập.',
    inspect_no_handles: 'Không có phân bổ handle chi tiết cho tiến trình này.',
    stat_private: 'Bộ nhớ riêng', stat_threads: 'Luồng', stat_handles: 'Handle', stat_pf: 'Lỗi trang',
    toast_prot_paused: 'Đã tạm dừng bảo vệ (chỉ quan sát)',
    toast_prot_enabled: 'Đã bật bảo vệ tự động cho ứng dụng đang dùng',
    toast_restored: 'Đã khôi phục ưu tiên mặc định',
    toast_sampling_paused: 'Đã tạm dừng cập nhật trực tiếp',
    toast_sampling_resumed: 'Đã tiếp tục cập nhật trực tiếp',
    sorted_by: (col, dir) => `Đã sắp xếp theo ${col} (${dir === 'ascending' ? 'tăng dần' : 'giảm dần'})`,
  },
  en: {
    nav_section_monitor: 'Monitor', nav_section_system: 'System',
    sidebar_search: 'Commands & search...', sidebar_pulse_title: 'Governor Pulse',
    sidebar_svc_short: '24/7 Service', sidebar_local_short: 'Standalone',
    sidebar_collapse: 'Collapse sidebar', sidebar_expand: 'Expand sidebar',
    sidebar_toggle_theme: 'Toggle color theme', sidebar_switch_lang: 'Switch language',
    pulse_lat: (q, b) => `Latency q̂: ${q} / ${b} ms`,
    pulse_mode: (en, n) => `${en ? 'Protect' : 'Observe'} · ${n} restrained`,
    pulse_foot: (m, p) => `Web ${m} MiB · ${p} procs`,
    nav_processes: 'Processes', nav_performance: 'Performance', nav_analytics: 'Analytics',
    nav_wait_chains: 'Wait Chains', nav_startup: 'Startup', nav_services: 'Services',
    nav_activity: 'Activity', nav_ports: 'Ports', nav_diagnostics: 'Diagnostics',
    cmd_placeholder: 'Jump to view, run command, or inspect live process…',
    cmd_hint_nav: '↑↓ Navigate · Enter Run · Esc Close',
    cmd_empty: 'No matching view, command, or process.',
    cmd_group_view: 'View', cmd_group_action: 'Action', cmd_group_proc: 'Inspect',
    cmd_toggle_mode: 'Toggle Background Protection Mode',
    cmd_restore_all: 'Restore All Default Priorities',
    cmd_toggle_pause: 'Pause / Resume Live Sampling',
    cmd_toggle_theme: 'Switch Light / Dark Theme',
    cmd_toggle_lang: 'Switch Language (VI / EN)',
    cmd_open_welcome: 'Open TaskGov Welcome Guide',
    wait_states_title: 'System-wide Windows thread states & wait queues',
    wait_proc_list: 'Processes by wait queue',
    wait_chains_heading: 'Live lock wait chains (Windows Wait Chain Traversal)',
    wait_col_state: 'State', wait_col_reason: 'Wait Reason (KWAIT_REASON)',
    wait_none: 'No cross-thread lock contention or deadlock cycles detected.',
    st_running: 'Running', st_ready: 'Ready', st_sync_wait: 'Sync/IPC wait',
    st_delay: 'Timer sleep', st_io_wait: 'I/O & page', st_suspended: 'Suspended',
    startup_col_loc: 'Location', startup_col_impact: 'Impact',
    startup_enabled: 'Enabled', startup_disabled: 'Disabled',
    svc_running: 'Running', svc_stopped: 'Stopped', svc_protected: 'Protected',
    svc_start: 'Start', svc_stop: 'Stop', svc_restart: 'Restart',
    svc_col_name: 'Service', svc_col_desc: 'Display name', svc_col_actions: 'Actions',
    act_end_tree: 'End tree', act_dump: 'Dump',
    inspect_tab_overview: 'Overview & Handles', inspect_tab_wait: 'Wait Chain & Affinity',
    apply_affinity: 'Apply Affinity',
    action_terminated_tree: (n, p) => `Ended process tree ${n} (PID ${p})`,
    action_dump_ok: (n, d) => `Created memory dump for ${n}: ${d}`,
    conn_connecting: 'Connecting…', conn_service: 'Background service',
    conn_disconnected: 'Service disconnected', conn_standalone: 'Standalone mode',
    theme_light: 'Light', theme_dark: 'Dark', lang_code: 'EN', welcome_guide: 'Welcome guide',
    restore_defaults: 'Restore defaults', pause: 'Pause', resume: 'Resume',
    enable_protection: 'Enable protection', pause_protection: 'Pause protection',
    active_window: 'Active window',
    metric_cpu: 'CPU', metric_memory: 'Memory', metric_gpu: 'GPU', metric_response: 'Response time',
    metric_disk: 'Disk', metric_network: 'Network', unavailable: 'Unavailable',
    resp_tooltip: 'Upper-bound scheduler dispatch latency against your configured response budget',
    filter_placeholder: 'Filter by process name or PID (press /)', clear: 'Clear', sort_lbl: 'Sort',
    col_process: 'Process', col_pid: 'PID', col_cpu: 'CPU', col_memory: 'Memory',
    col_disk: 'Disk', col_status: 'Status', inspect: 'Inspect',
    badge_high_load: 'High load', badge_active: 'Active', badge_restrained: 'Restrained',
    act_restrain: 'Lower priority', act_restore: 'Restore', act_trim: 'Trim memory',
    act_open_folder: 'Open folder', act_end_task: 'End task',
    act_confirm_end: 'Confirm end?', act_cancel: 'Cancel',
    mode_grouped: 'Grouped', mode_flat: 'Flat', mode_tree: 'Tree',
    cat_all: 'All', cat_apps: 'Apps', cat_bg: 'Background', cat_high: 'High load',
    perf_per_core_title: 'Live per-logical-core CPU utilization',
    perf_core_meta: (pk, n) => `Peak core ${pk}%  •  ${n} logical`,
    analytics_uptime: 'System uptime', analytics_cpu_stats: 'Avg / peak CPU',
    analytics_latency_pct: 'Latency p50 / p95 / p99', analytics_interventions: 'Actions & trimmed RAM',
    analytics_mem_comp: 'Physical memory composition', analytics_mem_active: 'User apps',
    analytics_mem_standby: 'Background & system', analytics_mem_free: 'Available',
    analytics_top_cpu: 'Top 5 apps by CPU', analytics_top_mem: 'Top 5 apps by memory',
    action_terminated: (n, p) => `Ended task ${n} (PID ${p})`,
    action_folder_ok: 'Opened executable folder in Windows Explorer',
    action_folder_none: 'Executable path is unavailable for this protected process',
    reconcile_groups: (g, p) => `${g} groups / ${p} processes`,
    inspect_cpu_trend: 'Live CPU trend',
    action_protected: 'Safely refused: kernel, self, or Realtime process is protected',
    action_denied: 'Access denied — process is elevated or protected by Windows',
    action_not_found: 'Process is no longer present in the live snapshot',
    action_restrained: (n, p) => `Lowered priority + EcoQoS on ${n} (PID ${p})`,
    action_restored: (n, p) => `Restored original priority on ${n} (PID ${p})`,
    action_trimmed: (n, p, saved, after) => `Trimmed ${n} (PID ${p}): reclaimed ${saved} -> ${after}`,
    show_fewer: 'Show fewer', show_more: (n) => `Show more (${n} remaining)`,
    reconcile_match: (a, b) => `${a} matching of ${b} processes`,
    reconcile_shown: (a, b) => `${a} of ${b} processes`,
    cpu_sub: (p, t) => `${p} processes, ${t} threads`,
    ram_sub: (u, t) => `${u} GB used of ${t} GB`,
    gpu_sub: (m) => `${m} MiB graphics memory`, no_gpu_counter: 'No active GPU counter',
    disk_sub: (r, w) => `Read ${r}   Write ${w}`, net_sub: (d, u) => `Download ${d}   Upload ${u}`,
    activity_empty_title: 'No protection actions recorded yet',
    activity_empty_desc: 'System load is within your response-time target.',
    outcome_applied: 'Applied', outcome_preview: 'Preview', outcome_observed: 'Observed',
    outcome_denied: 'Access limited', outcome_exited: 'Process exited', outcome_failed: 'Failed', outcome_skipped: 'Skipped',
    system_lbl: 'System',
    listening_only: 'Listening only', all_endpoints: 'All endpoints', refresh: 'Refresh',
    ports_loading: 'Loading network endpoints…',
    ports_meta: (a, b) => `${a} shown of ${b} endpoints`,
    port_proto: 'Protocol', port_local: 'Local address', port_remote: 'Remote address', port_state: 'State',
    diag_gate_title: 'Conformal latency gate',
    diag_qhat: (q, b) => `q_hat ${q} ms / budget ${b} ms`,
    diag_foot: (c, u, d) => `e-CUSUM ${c}   uPIP blockers ${u}   Deadlock cycles ${d}`,
    diag_conn: 'Connection', diag_conn_ipc: 'Named Pipe IPC thin client', diag_conn_standalone: 'Standalone local collector',
    diag_svc_overhead: 'Service overhead', diag_web_footprint: 'Web console footprint',
    diag_restrained: 'Restrained processes', diag_topo: 'CPU topology',
    diag_svc_handles: (m, h) => `${m} MiB RSS   ${h} service handles`,
    diag_restraints_val: (e, a) => `${e} enforced   ${a} tracked`,
    diag_cores_val: (n, m) => `${n} logical cores (${m})`,
    welcome_title_1: 'Welcome to TaskGov',
    welcome_desc_1: 'Keeps your active window responsive when background builds, video exports, or updates saturate your CPU — with automatic full restoration on exit.',
    fact_processor: 'Processor', fact_memory: 'Memory', fact_engine: 'Engine',
    fact_cores: (n) => `${n} logical cores`, fact_svc_ok: 'Service connected', fact_standalone: 'Standalone ready',
    welcome_title_2: 'Choose how TaskGov runs',
    welcome_desc_2: 'You can switch modes or restore default priorities at any time.',
    setup_prot_title: 'Background protection',
    setup_prot_desc: 'Lower heavy background tasks automatically when active apps need CPU.',
    mode_protect: 'Protect active apps', mode_observe: 'Observe only',
    setup_svc_title: 'Background service',
    setup_svc_ok: 'Connected to the local TaskGov background service.',
    setup_svc_standalone: 'Running directly in this session. Install the service for 24/7 logon startup.',
    chip_svc_active: 'Service active', chip_standalone: 'Standalone',
    skip: 'Skip', back: 'Back', continue_btn: 'Continue', open_taskgov: 'Open TaskGov',
    close: 'Close', kernel_handles: 'Kernel handle types',
    inspect_loading: 'Loading process details…',
    inspect_protected: 'Protected or kernel process',
    inspect_exited: 'Process has exited or is no longer accessible.',
    inspect_no_handles: 'Kernel handle breakdown is unavailable for this process.',
    stat_private: 'Private memory', stat_threads: 'Threads', stat_handles: 'Handles', stat_pf: 'Page faults',
    toast_prot_paused: 'Protection paused (observe only)',
    toast_prot_enabled: 'Background protection enabled',
    toast_restored: 'Restored default priorities',
    toast_sampling_paused: 'Live sampling paused',
    toast_sampling_resumed: 'Live sampling resumed',
    sorted_by: (col, dir) => `Sorted by ${col}, ${dir}`,
  },
};

export function detectInitialLang(params) {
  const q = params.get('lang');
  if (q === 'vi' || q === 'en') return q;
  try {
    const saved = localStorage.getItem('taskgov.lang');
    if (saved === 'vi' || saved === 'en') return saved;
  } catch (_) {}
  return (navigator.language || '').toLowerCase().startsWith('vi') ? 'vi' : 'en';
}

export function formatOutcome(o, d) {
  if (o === 'applied') return { tag: d.outcome_applied, kind: 'applied' };
  if (o === 'dry_run_logged') return { tag: d.outcome_preview, kind: 'preview' };
  if (o === 'diagnostic_only') return { tag: d.outcome_observed, kind: 'other' };
  if (o === 'access_denied_backoff') return { tag: d.outcome_denied, kind: 'other' };
  if (o === 'identity_mismatch_skipped') return { tag: d.outcome_exited, kind: 'other' };
  if (o && typeof o === 'object' && 'failed' in o) return { tag: d.outcome_failed, kind: 'failed' };
  return { tag: d.outcome_skipped, kind: 'other' };
}

export function formatAction(a, lang) {
  const vi = lang === 'vi';
  if (!a || typeof a !== 'object') return vi ? 'Ghi nhận sự kiện chính sách' : 'Recorded policy event';
  switch (a.kind) {
    case 'restrain_process':
      if (vi) return a.core_tier ? `Hạ ưu tiên xuống ${a.priority || 'dưới chuẩn'} trên cụm lõi ${a.core_tier}` : `Hạ ưu tiên xuống ${a.priority || 'dưới chuẩn'}`;
      return a.core_tier ? `Lowered priority to ${a.priority || 'below normal'} on ${a.core_tier} cores` : `Lowered priority to ${a.priority || 'below normal'}`;
    case 'restore_process':
      return vi ? 'Khôi phục ưu tiên và cụm lõi ban đầu' : 'Restored original priority and cores';
    case 'apply_static_rule':
      return vi ? 'Áp dụng quy tắc tùy chỉnh' : 'Applied custom policy rule';
    case 'trim_working_set':
      return vi ? `Thu gọn bộ nhớ nhàn rỗi (${fmtMib(a.rss_bytes || 0)})` : `Trimmed idle memory (${fmtMib(a.rss_bytes || 0)})`;
    case 'refault_backoff':
      return vi ? `Tạm hoãn thu gọn RAM ${a.next_cooldown_secs || 0}s để tránh lỗi trang lặp` : `Paused memory trim for ${a.next_cooldown_secs || 0}s to prevent refaults`;
    case 'report_deadlock_cycle':
      return vi ? `Phát hiện chu trình chờ khóa giữa PID ${a.foreground_pid} và PID ${a.involved_pid}` : `Detected wait cycle between PID ${a.foreground_pid} and PID ${a.involved_pid}`;
    case 'switch_power_plan':
      return vi ? `Chuyển gói năng lượng sang ${a.plan_name || 'tùy chỉnh'}` : `Switched power plan to ${a.plan_name || 'custom'}`;
    case 'restore_power_plan':
      return vi ? 'Khôi phục gói năng lượng ban đầu' : 'Restored original power plan';
    case 'terminate_process':
      return vi ? 'Kết thúc tiến trình theo yêu cầu người dùng' : 'Ended process at operator request';
    default:
      return String(a.kind || 'event').replace(/_/g, ' ');
  }
}

export function formatManualActionMsg(out, d) {
  if (!out.ok) {
    if (out.code === 'protected_system' || out.code === 'protected_self' || out.code === 'protected_realtime') {
      return d.action_protected;
    }
    if (out.code === 'access_denied') return d.action_denied;
    if (out.code === 'not_found') return d.action_not_found;
    return out.detail || out.error || 'Action failed';
  }
  if (out.action === 'restrain') return d.action_restrained(out.process_name, out.pid);
  if (out.action === 'restore') return d.action_restored(out.process_name, out.pid);
  if (out.action === 'terminate') return d.action_terminated(out.process_name, out.pid);
  if (out.action === 'terminate_tree') return d.action_terminated_tree(out.process_name, out.pid);
  if (out.action === 'create_dump') return d.action_dump_ok(out.process_name, out.detail || '');
  if (out.action === 'trim') {
    const before = out.rss_before_bytes || 0;
    const after = out.rss_after_bytes || 0;
    const saved = fmtMib(Math.max(0, before - after));
    return d.action_trimmed(out.process_name, out.pid, saved, fmtMib(after));
  }
  return out.detail || 'OK';
}
