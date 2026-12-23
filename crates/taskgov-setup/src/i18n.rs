//! Bilingual Vietnamese / English localization for `TaskGovSetup.exe` (`#[forbid(unsafe_code)]`).

/// Supported installer UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupLocale {
    Vi,
    En,
}

impl SetupLocale {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "vi" | "vn" | "vietnamese" => Some(Self::Vi),
            "en" | "english" => Some(Self::En),
            _ => None,
        }
    }
}

/// Complete localized copy for the frameless installer stages.
#[derive(Debug, Clone, Copy)]
pub struct SetupStrings {
    pub window_title: &'static str,
    pub preparing_title: &'static str,
    pub preparing_sub: &'static str,
    pub stopping_sub: &'static str,
    pub downloading_title: &'static str,
    pub downloading_sub: &'static str,
    pub verifying_local_sub: &'static str,
    pub verifying_sha_sub: &'static str,
    pub installing_title: &'static str,
    pub configuring_sub: &'static str,
    pub starting_title: &'static str,
    pub starting_sub: &'static str,
    pub ready_title: &'static str,
    pub ready_sub: &'static str,
    pub error_title: &'static str,
    pub error_pipe_sub: &'static str,
    pub zero_config_sub: &'static str,
}

const VI: SetupStrings = SetupStrings {
    window_title: "Cài đặt TaskGov",
    preparing_title: "Đang chuẩn bị TaskGov…",
    preparing_sub: "Đang thiết lập bản cài đặt cục bộ",
    stopping_sub: "Đang dừng an toàn dịch vụ nền hiện tại",
    downloading_title: "Đang tải xuống TaskGov…",
    downloading_sub: "Đang tải bản phát hành Windows đã xác thực",
    verifying_local_sub: "Đang kiểm tra tệp thực thi cục bộ",
    verifying_sha_sub: "Đang xác thực mã băm SHA-256",
    installing_title: "Đang cài đặt TaskGov…",
    configuring_sub: "Đang cấu hình dịch vụ nền và lối tắt",
    starting_title: "Đang khởi động TaskGov…",
    starting_sub: "Đang chờ dịch vụ nền phản hồi",
    ready_title: "TaskGov đã sẵn sàng",
    ready_sub: "Đang mở bảng điều khiển desktop",
    error_title: "Không thể hoàn tất cài đặt",
    error_pipe_sub: "Dịch vụ nền không phản hồi. Hãy kiểm tra setup.log.",
    zero_config_sub: "Tự động thiết lập — không cần thao tác thêm",
};

const EN: SetupStrings = SetupStrings {
    window_title: "TaskGov Setup",
    preparing_title: "Preparing TaskGov…",
    preparing_sub: "Setting up your local installation",
    stopping_sub: "Stopping existing background service cleanly",
    downloading_title: "Downloading TaskGov…",
    downloading_sub: "Fetching latest verified Windows release",
    verifying_local_sub: "Verifying local binary",
    verifying_sha_sub: "Verifying SHA-256 checksum",
    installing_title: "Installing TaskGov…",
    configuring_sub: "Configuring background service and shortcuts",
    starting_title: "Starting TaskGov…",
    starting_sub: "Waiting for background service",
    ready_title: "TaskGov is ready",
    ready_sub: "Opening TaskGov",
    error_title: "Installation could not complete",
    error_pipe_sub: "Background service did not respond. Check setup.log.",
    zero_config_sub: "Zero configuration required",
};

pub const fn strings(locale: SetupLocale) -> &'static SetupStrings {
    match locale {
        SetupLocale::Vi => &VI,
        SetupLocale::En => &EN,
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

/// Curated OKLCH Light & Dark palette for `TaskGovSetup.exe` matching `wtm gui` & `wtm web`.
#[derive(Clone, Copy)]
pub struct SetupTheme {
    pub bg: u32,
    pub border: u32,
    pub track: u32,
    pub fill: u32,
    pub signal: u32,
    pub signal_text: u32,
    pub title_text: u32,
    pub sub_text: u32,
    pub err_sub_text: u32,
    pub logo_tl: u32,
    pub logo_tr: u32,
    pub logo_bl: u32,
    pub logo_br: u32,
    pub ctrl_hover: u32,
    pub close_hover: u32,
    pub ctrl_ink: u32,
    pub close_hover_ink: u32,
}

impl SetupTheme {
    pub const fn for_light(is_light: bool) -> Self {
        if is_light {
            Self {
                bg: rgb(253, 252, 250),
                border: argb(255, 217, 213, 206),
                track: argb(255, 228, 224, 217),
                fill: argb(255, 26, 27, 33),
                signal: argb(255, 198, 46, 33),
                signal_text: rgb(198, 46, 33),
                title_text: rgb(22, 23, 28),
                sub_text: rgb(95, 97, 108),
                err_sub_text: rgb(164, 48, 38),
                logo_tl: argb(255, 22, 23, 28),
                logo_tr: argb(255, 198, 46, 33),
                logo_bl: argb(255, 72, 74, 86),
                logo_br: argb(255, 174, 169, 160),
                ctrl_hover: argb(255, 234, 230, 224),
                close_hover: argb(255, 198, 46, 33),
                ctrl_ink: argb(255, 95, 97, 108),
                close_hover_ink: argb(255, 253, 252, 250),
            }
        } else {
            Self {
                bg: rgb(19, 20, 25),
                border: argb(255, 44, 46, 56),
                track: argb(255, 44, 46, 56),
                fill: argb(255, 241, 240, 237),
                signal: argb(255, 240, 91, 79),
                signal_text: rgb(240, 91, 79),
                title_text: rgb(241, 240, 237),
                sub_text: rgb(146, 148, 162),
                err_sub_text: rgb(238, 136, 126),
                logo_tl: argb(255, 241, 240, 237),
                logo_tr: argb(255, 240, 91, 79),
                logo_bl: argb(255, 181, 183, 194),
                logo_br: argb(255, 69, 71, 84),
                ctrl_hover: argb(255, 36, 38, 47),
                close_hover: argb(255, 180, 44, 34),
                ctrl_ink: argb(255, 181, 183, 194),
                close_hover_ink: argb(255, 248, 247, 245),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_i18n_is_complete_and_distinct() {
        for loc in [SetupLocale::Vi, SetupLocale::En] {
            let s = strings(loc);
            for field in [
                s.window_title,
                s.preparing_title,
                s.downloading_title,
                s.installing_title,
                s.configuring_sub,
                s.starting_title,
                s.ready_title,
                s.error_title,
                s.error_pipe_sub,
            ] {
                assert!(!field.trim().is_empty(), "empty setup i18n string");
            }
        }
        assert_ne!(
            strings(SetupLocale::Vi).installing_title,
            strings(SetupLocale::En).installing_title
        );
    }
}
