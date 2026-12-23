//! First-class bilingual Vietnamese / English (`vi` / `en`) localization table for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Uses natural, idiomatic Vietnamese alongside crisp sentence-case English and verifies full
//! dictionary completeness in unit tests.

use taskgov_policy::{DecisionOutcome, GovernorAction, ManualActionKind, ManualActionResult};

use super::theme::GuiView;
use crate::format::fmt_mib;

/// Supported interface language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    Vi,
    En,
}

impl Locale {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Vi => Self::En,
            Self::En => Self::Vi,
        }
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::Vi => "vi",
            Self::En => "en",
        }
    }

    pub const fn switch_label(self) -> &'static str {
        match self {
            Self::Vi => "VI",
            Self::En => "EN",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "vi" | "vn" | "vietnamese" => Some(Self::Vi),
            "en" | "english" => Some(Self::En),
            _ => None,
        }
    }
}

/// Complete localized UI copy for `wtm gui`.
#[derive(Debug, Clone, Copy)]
pub struct UiStrings {
    pub nav_section_monitor: &'static str,
    pub nav_section_system: &'static str,
    pub sidebar_search: &'static str,
    pub sidebar_pulse_title: &'static str,
    pub sidebar_svc_short: &'static str,
    pub sidebar_offline_short: &'static str,
    pub sidebar_local_short: &'static str,
    pub nav_processes: &'static str,
    pub nav_performance: &'static str,
    pub nav_analytics: &'static str,
    pub nav_wait_chains: &'static str,
    pub nav_startup: &'static str,
    pub nav_services: &'static str,
    pub nav_activity: &'static str,
    pub nav_ports: &'static str,
    pub nav_diagnostics: &'static str,
    pub conn_disconnected: &'static str,
    pub welcome_guide: &'static str,
    pub theme_light_short: &'static str,
    pub theme_dark_short: &'static str,
    pub active_window_prefix: &'static str,
    pub enable_protection: &'static str,
    pub pause_protection: &'static str,
    pub pause: &'static str,
    pub resume: &'static str,
    pub restore_defaults: &'static str,
    pub toast_protection_paused: &'static str,
    pub toast_protection_enabled: &'static str,
    pub toast_sampling_paused: &'static str,
    pub toast_restored_defaults: &'static str,
    pub metric_cpu: &'static str,
    pub metric_memory: &'static str,
    pub metric_gpu: &'static str,
    pub metric_response: &'static str,
    pub metric_disk: &'static str,
    pub metric_network: &'static str,
    pub unavailable: &'static str,
    pub col_process: &'static str,
    pub col_pid: &'static str,
    pub col_cpu: &'static str,
    pub col_memory: &'static str,
    pub col_disk: &'static str,
    pub col_status: &'static str,
    pub badge_high_load: &'static str,
    pub badge_active: &'static str,
    pub badge_restrained: &'static str,
    pub search_placeholder: &'static str,
    pub search_no_match: &'static str,
    pub act_restrain: &'static str,
    pub act_restore: &'static str,
    pub act_trim: &'static str,
    pub act_open_folder: &'static str,
    pub act_end_task: &'static str,
    pub act_confirm_end: &'static str,
    pub act_end_tree: &'static str,
    pub act_dump: &'static str,
    pub act_wait_chain: &'static str,
    pub act_cancel: &'static str,
    pub st_running: &'static str,
    pub st_ready: &'static str,
    pub st_sync_wait: &'static str,
    pub st_delay: &'static str,
    pub st_io_wait: &'static str,
    pub st_suspended: &'static str,
    pub startup_enabled: &'static str,
    pub startup_disabled: &'static str,
    pub svc_running: &'static str,
    pub svc_stopped: &'static str,
    pub svc_start: &'static str,
    pub svc_stop: &'static str,
    pub svc_restart: &'static str,
    pub svc_protected: &'static str,
    pub mode_grouped: &'static str,
    pub mode_flat: &'static str,
    pub mode_tree: &'static str,
    pub cat_all: &'static str,
    pub cat_apps: &'static str,
    pub cat_bg: &'static str,
    pub cat_high: &'static str,
    pub analytics_uptime: &'static str,
    pub analytics_cpu_stats: &'static str,
    pub analytics_latency_pct: &'static str,
    pub analytics_interventions: &'static str,
    pub analytics_mem_comp: &'static str,
    pub analytics_mem_active: &'static str,
    pub analytics_mem_standby: &'static str,
    pub analytics_mem_free: &'static str,
    pub analytics_top_cpu: &'static str,
    pub analytics_top_mem: &'static str,
    pub perf_per_core_title: &'static str,
    pub toast_opened_folder: &'static str,
    pub toast_no_exe_path: &'static str,
    pub inspector_cpu_trend: &'static str,
    pub inspector_handles_title: &'static str,
    pub inspector_handles_loading: &'static str,
    pub inspector_handles_unavailable: &'static str,
    pub ports_listen_only: &'static str,
    pub ports_all: &'static str,
    pub ports_refresh: &'static str,
    pub ports_col_proto: &'static str,
    pub ports_col_local: &'static str,
    pub ports_col_remote: &'static str,
    pub ports_col_state: &'static str,
    pub ports_empty: &'static str,
    pub activity_click_hint: &'static str,
    pub toast_action_protected: &'static str,
    pub toast_action_access_denied: &'static str,
    pub toast_action_not_found: &'static str,
    pub show_all_prefix: &'static str,
    pub protected_process: &'static str,
    pub close: &'static str,
    pub no_gpu_counter: &'static str,
    pub read_lbl: &'static str,
    pub write_lbl: &'static str,
    pub download_lbl: &'static str,
    pub upload_lbl: &'static str,
    pub activity_empty_title: &'static str,
    pub activity_empty_desc: &'static str,
    pub outcome_applied: &'static str,
    pub outcome_preview: &'static str,
    pub outcome_failed: &'static str,
    pub outcome_skipped: &'static str,
    pub system_lbl: &'static str,
    pub diag_gate_title: &'static str,
    pub diag_conn: &'static str,
    pub diag_conn_ipc: &'static str,
    pub diag_conn_standalone: &'static str,
    pub diag_svc_overhead: &'static str,
    pub diag_gui_footprint: &'static str,
    pub diag_restrained: &'static str,
    pub diag_cores: &'static str,
    pub welcome_title_1: &'static str,
    pub welcome_desc_1a: &'static str,
    pub welcome_desc_1b: &'static str,
    pub fact_processor: &'static str,
    pub fact_memory: &'static str,
    pub fact_engine: &'static str,
    pub fact_svc_connected: &'static str,
    pub fact_standalone_ready: &'static str,
    pub welcome_title_2: &'static str,
    pub welcome_desc_2: &'static str,
    pub setup_prot_title: &'static str,
    pub setup_prot_desc: &'static str,
    pub mode_protect: &'static str,
    pub mode_observe: &'static str,
    pub setup_svc_title: &'static str,
    pub setup_svc_connected: &'static str,
    pub setup_svc_standalone: &'static str,
    pub chip_svc_active: &'static str,
    pub chip_standalone: &'static str,
    pub skip: &'static str,
    pub continue_btn: &'static str,
    pub back_btn: &'static str,
    pub open_taskgov: &'static str,
}

const VI: UiStrings = UiStrings {
    nav_section_monitor: "Giám sát",
    nav_section_system: "Hệ thống",
    sidebar_search: "Tìm nhanh...",
    sidebar_pulse_title: "Nhịp điều phối",
    sidebar_svc_short: "Dịch vụ 24/7",
    sidebar_offline_short: "Ngoại tuyến",
    sidebar_local_short: "Độc lập",
    nav_processes: "Tiến trình",
    nav_performance: "Hiệu năng",
    nav_analytics: "Thống kê",
    nav_wait_chains: "Vòng đợi",
    nav_startup: "Khởi động",
    nav_services: "Dịch vụ",
    nav_activity: "Hoạt động",
    nav_ports: "Cổng mạng",
    nav_diagnostics: "Chẩn đoán",
    conn_disconnected: "Mất kết nối dịch vụ",
    welcome_guide: "Hướng dẫn nhanh",
    theme_light_short: "Sáng",
    theme_dark_short: "Tối",
    active_window_prefix: "Cửa sổ đang dùng:",
    enable_protection: "Bật bảo vệ",
    pause_protection: "Tạm tắt bảo vệ",
    pause: "Tạm dừng",
    resume: "Tiếp tục",
    restore_defaults: "Khôi phục mặc định",
    toast_protection_paused: "Đã tạm dừng bảo vệ (chỉ quan sát)",
    toast_protection_enabled: "Đã bật bảo vệ tự động cho ứng dụng đang dùng",
    toast_sampling_paused: "Đã tạm dừng cập nhật trực tiếp",
    toast_restored_defaults: "Đã khôi phục ưu tiên mặc định",
    metric_cpu: "CPU",
    metric_memory: "Bộ nhớ",
    metric_gpu: "GPU",
    metric_response: "Độ trễ phản hồi",
    metric_disk: "Ổ đĩa",
    metric_network: "Mạng",
    unavailable: "Không có",
    col_process: "Tiến trình",
    col_pid: "PID",
    col_cpu: "CPU",
    col_memory: "Bộ nhớ",
    col_disk: "Ổ đĩa",
    col_status: "Trạng thái",
    badge_high_load: "Tải cao",
    badge_active: "Đang dùng",
    badge_restrained: "Đang kìm hãm",
    search_placeholder: "Lọc tên tiến trình hoặc PID... (nhấn /)",
    search_no_match: "Không tìm thấy tiến trình khớp bộ lọc",
    act_restrain: "Hạ ưu tiên",
    act_restore: "Khôi phục",
    act_trim: "Thu gọn RAM",
    act_open_folder: "Mở thư mục",
    act_end_task: "Kết thúc tác vụ",
    act_confirm_end: "Kết thúc tiến trình",
    act_end_tree: "Kết thúc cây",
    act_dump: "Xuất Dump",
    act_wait_chain: "Vòng đợi",
    act_cancel: "Hủy",
    st_running: "Đang chạy",
    st_ready: "Sẵn sàng",
    st_sync_wait: "Chờ khóa/IPC",
    st_delay: "Ngủ/Hẹn giờ",
    st_io_wait: "Chờ I/O",
    st_suspended: "Tạm treo",
    startup_enabled: "Đang bật",
    startup_disabled: "Đã tắt",
    svc_running: "Đang chạy",
    svc_stopped: "Đã dừng",
    svc_start: "Chạy",
    svc_stop: "Dừng",
    svc_restart: "Khởi động lại",
    svc_protected: "Bảo vệ",
    mode_grouped: "Gom cụm",
    mode_flat: "Phẳng",
    mode_tree: "Cây",
    cat_all: "Tất cả",
    cat_apps: "Ứng dụng",
    cat_bg: "Nền & Hệ thống",
    cat_high: "Tải cao",
    analytics_uptime: "Thời gian hoạt động",
    analytics_cpu_stats: "CPU trung bình / đỉnh",
    analytics_latency_pct: "Độ trễ p50 / p95 / p99",
    analytics_interventions: "Can thiệp & giải phóng",
    analytics_mem_comp: "Phân bổ bộ nhớ vật lý",
    analytics_mem_active: "Ứng dụng đang chạy",
    analytics_mem_standby: "Nền & Hệ thống",
    analytics_mem_free: "Còn trống",
    analytics_top_cpu: "Top 5 ứng dụng dùng CPU",
    analytics_top_mem: "Top 5 ứng dụng dùng RAM",
    perf_per_core_title: "Tải trực tiếp từng luồng CPU",
    toast_opened_folder: "Đã mở thư mục chứa tệp thực thi trong Explorer",
    toast_no_exe_path: "Không thể truy cập đường dẫn tệp thực thi của tiến trình này",
    inspector_cpu_trend: "Xu hướng CPU trực tiếp",
    inspector_handles_title: "Handle nhân hàng đầu",
    inspector_handles_loading: "Đang đọc handle nhân...",
    inspector_handles_unavailable: "Không có quyền đọc chi tiết handle cho tiến trình này",
    ports_listen_only: "Chỉ cổng lắng nghe",
    ports_all: "Tất cả cổng",
    ports_refresh: "Làm mới",
    ports_col_proto: "Giao thức",
    ports_col_local: "Địa chỉ nội bộ",
    ports_col_remote: "Địa chỉ đích",
    ports_col_state: "Trạng thái",
    ports_empty: "Không có cổng mạng nào khớp bộ lọc",
    activity_click_hint: "Nhấp vào sự kiện để mở kiểm tra trực tiếp tiến trình đó",
    toast_action_protected: "Đã từ chối an toàn: tiến trình hệ thống/Realtime được bảo vệ",
    toast_action_access_denied:
        "Từ chối truy cập — tiến trình yêu cầu quyền Quản trị hoặc được Windows bảo vệ",
    toast_action_not_found: "Tiến trình đã thoát khỏi danh sách trực tiếp",
    show_all_prefix: "Xem tất cả",
    protected_process: "Tiến trình hệ thống hoặc được bảo vệ",
    close: "Đóng",
    no_gpu_counter: "Chưa phát hiện bộ đếm GPU",
    read_lbl: "Đọc",
    write_lbl: "Ghi",
    download_lbl: "Tải xuống",
    upload_lbl: "Tải lên",
    activity_empty_title: "Chưa có tác động bảo vệ nào được ghi nhận",
    activity_empty_desc: "Tải hệ thống đang nằm gọn trong ngưỡng độ trễ mục tiêu.",
    outcome_applied: "Đã áp dụng",
    outcome_preview: "Xem trước",
    outcome_failed: "Thất bại",
    outcome_skipped: "Bỏ qua",
    system_lbl: "Hệ thống",
    diag_gate_title: "Cổng độ trễ Conformal",
    diag_conn: "Kết nối",
    diag_conn_ipc: "Client mỏng qua Named Pipe IPC",
    diag_conn_standalone: "Bộ thu thập cục bộ độc lập",
    diag_svc_overhead: "Tải dịch vụ nền",
    diag_gui_footprint: "Tài nguyên giao diện",
    diag_restrained: "Tiến trình đang điều tiết",
    diag_cores: "Luồng xử lý",
    welcome_title_1: "Chào mừng đến với TaskGov",
    welcome_desc_1a: "Giữ cửa sổ bạn đang làm việc luôn mượt mà khi tác vụ nền như biên dịch,",
    welcome_desc_1b: "xuất video hay cập nhật chiếm trọn CPU — tự động khôi phục khi thoát.",
    fact_processor: "Bộ xử lý",
    fact_memory: "Bộ nhớ",
    fact_engine: "Động cơ",
    fact_svc_connected: "Dịch vụ đã kết nối",
    fact_standalone_ready: "Sẵn sàng (độc lập)",
    welcome_title_2: "Chọn cách TaskGov hoạt động",
    welcome_desc_2: "Bạn có thể chuyển chế độ hoặc khôi phục mặc định bất cứ lúc nào.",
    setup_prot_title: "Bảo vệ tiến trình nền",
    setup_prot_desc: "Tự động hạ ưu tiên tác vụ nền nặng khi ứng dụng đang mở cần CPU.",
    mode_protect: "Đang bảo vệ",
    mode_observe: "Chỉ quan sát",
    setup_svc_title: "Dịch vụ chạy nền 24/7",
    setup_svc_connected: "Đã kết nối với dịch vụ nền cục bộ.",
    setup_svc_standalone: "Đang chạy trực tiếp trong cửa sổ này.",
    chip_svc_active: "Đang hoạt động",
    chip_standalone: "Độc lập",
    skip: "Bỏ qua",
    continue_btn: "Tiếp tục",
    back_btn: "Quay lại",
    open_taskgov: "Mở TaskGov",
};

const EN: UiStrings = UiStrings {
    nav_section_monitor: "Monitor",
    nav_section_system: "System",
    sidebar_search: "Search...",
    sidebar_pulse_title: "Governor Pulse",
    sidebar_svc_short: "24/7 Service",
    sidebar_offline_short: "Offline",
    sidebar_local_short: "Standalone",
    nav_processes: "Processes",
    nav_performance: "Performance",
    nav_analytics: "Analytics",
    nav_wait_chains: "Wait Chains",
    nav_startup: "Startup",
    nav_services: "Services",
    nav_activity: "Activity",
    nav_ports: "Ports",
    nav_diagnostics: "Diagnostics",
    conn_disconnected: "Service disconnected",
    welcome_guide: "Welcome guide",
    theme_light_short: "Light",
    theme_dark_short: "Dark",
    active_window_prefix: "Active window:",
    enable_protection: "Enable protection",
    pause_protection: "Pause protection",
    pause: "Pause",
    resume: "Resume",
    restore_defaults: "Restore defaults",
    toast_protection_paused: "Protection paused (observe only)",
    toast_protection_enabled: "Background protection enabled",
    toast_sampling_paused: "Live sampling paused",
    toast_restored_defaults: "Restored default priorities",
    metric_cpu: "CPU",
    metric_memory: "Memory",
    metric_gpu: "GPU",
    metric_response: "Response time",
    metric_disk: "Disk",
    metric_network: "Network",
    unavailable: "Unavailable",
    col_process: "Process",
    col_pid: "PID",
    col_cpu: "CPU",
    col_memory: "Memory",
    col_disk: "Disk",
    col_status: "Status",
    badge_high_load: "High load",
    badge_active: "Active",
    badge_restrained: "Restrained",
    search_placeholder: "Filter by process name or PID... (press /)",
    search_no_match: "No processes match the current filter",
    act_restrain: "Lower priority",
    act_restore: "Restore",
    act_trim: "Trim memory",
    act_open_folder: "Open folder",
    act_end_task: "End task",
    act_confirm_end: "End process",
    act_end_tree: "End tree",
    act_dump: "Dump",
    act_wait_chain: "Wait chain",
    act_cancel: "Cancel",
    st_running: "Running",
    st_ready: "Ready",
    st_sync_wait: "Sync/IPC wait",
    st_delay: "Timer sleep",
    st_io_wait: "I/O & page",
    st_suspended: "Suspended",
    startup_enabled: "Enabled",
    startup_disabled: "Disabled",
    svc_running: "Running",
    svc_stopped: "Stopped",
    svc_start: "Start",
    svc_stop: "Stop",
    svc_restart: "Restart",
    svc_protected: "Protected",
    mode_grouped: "Grouped",
    mode_flat: "Flat",
    mode_tree: "Tree",
    cat_all: "All",
    cat_apps: "Apps",
    cat_bg: "Background",
    cat_high: "High load",
    analytics_uptime: "System uptime",
    analytics_cpu_stats: "Avg / peak CPU",
    analytics_latency_pct: "Latency p50 / p95 / p99",
    analytics_interventions: "Actions & trimmed RAM",
    analytics_mem_comp: "Physical memory composition",
    analytics_mem_active: "User apps",
    analytics_mem_standby: "Background & system",
    analytics_mem_free: "Available",
    analytics_top_cpu: "Top 5 apps by CPU",
    analytics_top_mem: "Top 5 apps by memory",
    perf_per_core_title: "Live per-logical-core CPU utilization",
    toast_opened_folder: "Opened executable folder in Windows Explorer",
    toast_no_exe_path: "Executable path is unavailable for this protected process",
    inspector_cpu_trend: "Live CPU trend",
    inspector_handles_title: "Top kernel handles",
    inspector_handles_loading: "Querying kernel handles...",
    inspector_handles_unavailable: "Kernel handle breakdown unavailable for this process",
    ports_listen_only: "Listening only",
    ports_all: "All endpoints",
    ports_refresh: "Refresh",
    ports_col_proto: "Proto",
    ports_col_local: "Local endpoint",
    ports_col_remote: "Remote endpoint",
    ports_col_state: "State",
    ports_empty: "No matching network endpoints",
    activity_click_hint: "Click any event row to inspect its live process",
    toast_action_protected: "Safely refused: kernel, self, or Realtime process is protected",
    toast_action_access_denied: "Access denied — process is elevated or protected by Windows",
    toast_action_not_found: "Process is no longer present in the live snapshot",
    show_all_prefix: "Show all",
    protected_process: "Protected or kernel process",
    close: "Close",
    no_gpu_counter: "No active GPU counter",
    read_lbl: "Read",
    write_lbl: "Write",
    download_lbl: "Download",
    upload_lbl: "Upload",
    activity_empty_title: "No protection actions recorded yet",
    activity_empty_desc: "System load is within your response-time target.",
    outcome_applied: "Applied",
    outcome_preview: "Preview",
    outcome_failed: "Failed",
    outcome_skipped: "Skipped",
    system_lbl: "System",
    diag_gate_title: "Conformal latency gate",
    diag_conn: "Connection",
    diag_conn_ipc: "Named Pipe IPC thin client",
    diag_conn_standalone: "Standalone local collector",
    diag_svc_overhead: "Service overhead",
    diag_gui_footprint: "Desktop UI footprint",
    diag_restrained: "Restrained processes",
    diag_cores: "Processor cores",
    welcome_title_1: "Welcome to TaskGov",
    welcome_desc_1a: "Keeps your active window responsive when background builds, video exports,",
    welcome_desc_1b: "or updates saturate your CPU — with automatic full restoration on exit.",
    fact_processor: "Processor",
    fact_memory: "Memory",
    fact_engine: "Engine",
    fact_svc_connected: "Service connected",
    fact_standalone_ready: "Standalone ready",
    welcome_title_2: "Choose how TaskGov runs",
    welcome_desc_2: "You can switch modes or restore default priorities at any time.",
    setup_prot_title: "Background protection",
    setup_prot_desc: "Lower heavy background tasks when active apps need CPU.",
    mode_protect: "Protect active apps",
    mode_observe: "Observe only",
    setup_svc_title: "Background service",
    setup_svc_connected: "Connected to local background service.",
    setup_svc_standalone: "Running locally in this window.",
    chip_svc_active: "Service active",
    chip_standalone: "Standalone",
    skip: "Skip",
    continue_btn: "Continue",
    back_btn: "Back",
    open_taskgov: "Open TaskGov",
};

pub const fn strings(locale: Locale) -> &'static UiStrings {
    match locale {
        Locale::Vi => &VI,
        Locale::En => &EN,
    }
}

pub const fn view_label(view: GuiView, locale: Locale) -> &'static str {
    let s = strings(locale);
    match view {
        GuiView::Processes => s.nav_processes,
        GuiView::Performance => s.nav_performance,
        GuiView::Analytics => s.nav_analytics,
        GuiView::WaitChains => s.nav_wait_chains,
        GuiView::Startup => s.nav_startup,
        GuiView::Services => s.nav_services,
        GuiView::Activity => s.nav_activity,
        GuiView::Ports => s.nav_ports,
        GuiView::Diagnostics => s.nav_diagnostics,
    }
}

pub fn outcome_label(outcome: &DecisionOutcome, locale: Locale) -> &'static str {
    let s = strings(locale);
    match outcome {
        DecisionOutcome::Applied => s.outcome_applied,
        DecisionOutcome::DryRunLogged => s.outcome_preview,
        DecisionOutcome::Failed(_) => s.outcome_failed,
        _ => s.outcome_skipped,
    }
}

pub fn plain_action(action: &GovernorAction, locale: Locale) -> String {
    match (locale, action) {
        (
            Locale::Vi,
            GovernorAction::RestrainProcess {
                priority,
                core_tier,
                ..
            },
        ) => match core_tier {
            Some(tier) => format!("Hạ ưu tiên xuống {priority:?} trên cụm lõi {tier:?}"),
            None => format!("Hạ ưu tiên xuống {priority:?}"),
        },
        (Locale::Vi, GovernorAction::RestoreProcess { .. }) => {
            "Khôi phục ưu tiên và cụm lõi ban đầu".into()
        }
        (
            Locale::Vi,
            GovernorAction::ApplyStaticRule {
                core_tier,
                priority,
                ..
            },
        ) => match (priority, core_tier) {
            (Some(p), Some(t)) => format!("Áp dụng quy tắc ({p:?}, lõi {t:?})"),
            (None, Some(t)) => format!("Ghim sang cụm lõi {t:?}"),
            (Some(p), None) => format!("Đặt ưu tiên {p:?}"),
            (None, None) => "Áp dụng quy tắc tùy chỉnh".into(),
        },
        (Locale::Vi, GovernorAction::TrimWorkingSet { rss_bytes, .. }) => {
            format!("Thu gọn bộ nhớ nhàn rỗi ({})", fmt_mib(*rss_bytes))
        }
        (
            Locale::Vi,
            GovernorAction::RefaultBackoff {
                next_cooldown_secs, ..
            },
        ) => format!("Tạm hoãn thu gọn RAM {next_cooldown_secs}s để tránh lỗi trang lặp"),
        (
            Locale::Vi,
            GovernorAction::ReportDeadlockCycle {
                foreground_pid,
                involved_pid,
            },
        ) => {
            format!("Phát hiện chu trình chờ khóa giữa PID {foreground_pid} và PID {involved_pid}")
        }
        (Locale::Vi, GovernorAction::SwitchPowerPlan { plan_name, .. }) => {
            format!("Chuyển gói năng lượng sang {plan_name}")
        }
        (Locale::Vi, GovernorAction::RestorePowerPlan { .. }) => {
            "Khôi phục gói năng lượng ban đầu".into()
        }
        (Locale::Vi, GovernorAction::TerminateProcess) => {
            "Kết thúc tiến trình theo yêu cầu người dùng".into()
        }
        (
            Locale::En,
            GovernorAction::RestrainProcess {
                priority,
                core_tier,
                ..
            },
        ) => match core_tier {
            Some(tier) => format!("Lowered priority to {priority:?} on {tier:?} cores"),
            None => format!("Lowered priority to {priority:?}"),
        },
        (Locale::En, GovernorAction::RestoreProcess { .. }) => {
            "Restored original priority and cores".into()
        }
        (
            Locale::En,
            GovernorAction::ApplyStaticRule {
                core_tier,
                priority,
                ..
            },
        ) => match (priority, core_tier) {
            (Some(p), Some(t)) => format!("Applied rule ({p:?}, {t:?} cores)"),
            (None, Some(t)) => format!("Placed on {t:?} cores"),
            (Some(p), None) => format!("Set priority to {p:?}"),
            (None, None) => "Applied custom policy rule".into(),
        },
        (Locale::En, GovernorAction::TrimWorkingSet { rss_bytes, .. }) => {
            format!("Trimmed idle memory ({})", fmt_mib(*rss_bytes))
        }
        (
            Locale::En,
            GovernorAction::RefaultBackoff {
                next_cooldown_secs, ..
            },
        ) => format!("Paused memory trim for {next_cooldown_secs}s to prevent refaults"),
        (
            Locale::En,
            GovernorAction::ReportDeadlockCycle {
                foreground_pid,
                involved_pid,
            },
        ) => format!("Detected wait cycle between PID {foreground_pid} and PID {involved_pid}"),
        (Locale::En, GovernorAction::SwitchPowerPlan { plan_name, .. }) => {
            format!("Switched power plan to {plan_name}")
        }
        (Locale::En, GovernorAction::RestorePowerPlan { .. }) => {
            "Restored original power plan".into()
        }
        (Locale::En, GovernorAction::TerminateProcess) => {
            "Ended process at operator request".into()
        }
    }
}

pub fn format_manual_action_toast(res: &ManualActionResult, locale: Locale) -> String {
    let t = strings(locale);
    if !res.ok {
        return match res.code.as_str() {
            "protected_system" | "protected_self" | "protected_realtime" => {
                t.toast_action_protected.to_string()
            }
            "access_denied" => t.toast_action_access_denied.to_string(),
            "not_found" => t.toast_action_not_found.to_string(),
            _ => res.detail.clone(),
        };
    }
    match (locale, res.action) {
        (Locale::Vi, ManualActionKind::Restrain) => format!(
            "Đã hạ ưu tiên & bật EcoQoS cho {} (PID {})",
            res.process_name, res.pid
        ),
        (Locale::En, ManualActionKind::Restrain) => format!(
            "Lowered priority + EcoQoS on {} (PID {})",
            res.process_name, res.pid
        ),
        (Locale::Vi, ManualActionKind::Restore) => format!(
            "Đã khôi phục ưu tiên ban đầu cho {} (PID {})",
            res.process_name, res.pid
        ),
        (Locale::En, ManualActionKind::Restore) => format!(
            "Restored original priority on {} (PID {})",
            res.process_name, res.pid
        ),
        (Locale::Vi, ManualActionKind::Trim) => {
            let reclaimed = match (res.rss_before_bytes, res.rss_after_bytes) {
                (Some(b), Some(a)) => fmt_mib(b.saturating_sub(a)),
                _ => "0 B".into(),
            };
            let after = res.rss_after_bytes.map(fmt_mib).unwrap_or_default();
            format!(
                "Đã thu gọn {} (PID {}): giải phóng {} -> {}",
                res.process_name, res.pid, reclaimed, after
            )
        }
        (Locale::En, ManualActionKind::Trim) => {
            let reclaimed = match (res.rss_before_bytes, res.rss_after_bytes) {
                (Some(b), Some(a)) => fmt_mib(b.saturating_sub(a)),
                _ => "0 B".into(),
            };
            let after = res.rss_after_bytes.map(fmt_mib).unwrap_or_default();
            format!(
                "Trimmed {} (PID {}): reclaimed {} -> {}",
                res.process_name, res.pid, reclaimed, after
            )
        }
        (Locale::Vi, ManualActionKind::Terminate) => {
            format!("Đã kết thúc tác vụ {} (PID {})", res.process_name, res.pid)
        }
        (Locale::En, ManualActionKind::Terminate) => {
            format!("Ended task {} (PID {})", res.process_name, res.pid)
        }
        (Locale::Vi, ManualActionKind::TerminateTree) => {
            format!(
                "Đã kết thúc cây tiến trình {} (PID {})",
                res.process_name, res.pid
            )
        }
        (Locale::En, ManualActionKind::TerminateTree) => {
            format!("Ended process tree {} (PID {})", res.process_name, res.pid)
        }
        (Locale::Vi, ManualActionKind::CreateDump) => {
            format!("Đã xuất tệp dump {}: {}", res.process_name, res.detail)
        }
        (Locale::En, ManualActionKind::CreateDump) => {
            format!(
                "Created memory dump for {}: {}",
                res.process_name, res.detail
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilingual_dictionaries_are_complete_and_distinct() {
        for loc in [Locale::Vi, Locale::En] {
            let s = strings(loc);
            let fields = [
                s.nav_processes,
                s.nav_performance,
                s.nav_analytics,
                s.nav_wait_chains,
                s.nav_startup,
                s.nav_services,
                s.nav_activity,
                s.nav_ports,
                s.nav_diagnostics,
                s.act_end_tree,
                s.act_dump,
                s.act_wait_chain,
                s.st_running,
                s.st_sync_wait,
                s.startup_enabled,
                s.svc_running,
                s.act_restrain,
                s.act_restore,
                s.act_trim,
                s.search_placeholder,
                s.ports_listen_only,
                s.sidebar_svc_short,
                s.sidebar_offline_short,
                s.conn_disconnected,
                s.sidebar_local_short,
                s.nav_section_monitor,
                s.nav_section_system,
                s.sidebar_search,
                s.sidebar_pulse_title,
                s.welcome_guide,
                s.enable_protection,
                s.pause_protection,
                s.restore_defaults,
                s.welcome_title_1,
                s.welcome_title_2,
                s.open_taskgov,
            ];
            for f in fields {
                assert!(!f.trim().is_empty(), "empty i18n field for {loc:?}");
            }
            for v in GuiView::ALL {
                assert!(!view_label(v, loc).is_empty());
            }
        }
        assert_ne!(
            strings(Locale::Vi).nav_processes,
            strings(Locale::En).nav_processes
        );
        assert_ne!(
            strings(Locale::Vi).enable_protection,
            strings(Locale::En).enable_protection
        );
    }
}
