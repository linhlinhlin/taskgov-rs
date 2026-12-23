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
    pub extracting_offline_sub: &'static str,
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
    extracting_offline_sub: "Đang giải nén gói ngoại tuyến đã xác thực",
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
    extracting_offline_sub: "Extracting verified offline payload",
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
    pub is_light: bool,
    pub bg: u32,
    pub border: u32,
    pub track: u32,
    pub fill: u32,
    pub signal: u32,
    pub signal_text: u32,
    pub title_text: u32,
    pub sub_text: u32,
    pub err_sub_text: u32,
    pub caption_text: u32,
    pub ctrl_hover: u32,
    pub close_hover: u32,
    pub ctrl_ink: u32,
    pub close_hover_ink: u32,
}

impl SetupTheme {
    pub const fn for_light(is_light: bool) -> Self {
        if is_light {
            Self {
                is_light: true,
                bg: rgb(253, 252, 250),
                border: argb(255, 228, 224, 218),
                track: argb(255, 232, 228, 222),
                fill: argb(255, 26, 27, 33),
                signal: argb(255, 214, 66, 39),
                signal_text: rgb(198, 46, 33),
                title_text: rgb(22, 23, 28),
                sub_text: rgb(95, 97, 108),
                err_sub_text: rgb(164, 48, 38),
                caption_text: rgb(106, 104, 100),
                ctrl_hover: argb(255, 234, 230, 224),
                close_hover: argb(255, 198, 46, 33),
                ctrl_ink: argb(255, 95, 97, 108),
                close_hover_ink: argb(255, 253, 252, 250),
            }
        } else {
            Self {
                is_light: false,
                bg: rgb(19, 20, 25),
                border: argb(255, 34, 36, 44),
                track: argb(255, 40, 42, 52),
                fill: argb(255, 241, 240, 237),
                signal: argb(255, 232, 91, 63),
                signal_text: rgb(232, 91, 63),
                title_text: rgb(241, 240, 237),
                sub_text: rgb(146, 148, 162),
                err_sub_text: rgb(238, 136, 126),
                caption_text: rgb(134, 136, 150),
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

    fn rel_lum(colorref: u32) -> f64 {
        let ch = |v: u8| {
            let s = v as f64 / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        let r = (colorref & 0xFF) as u8;
        let g = ((colorref >> 8) & 0xFF) as u8;
        let b = ((colorref >> 16) & 0xFF) as u8;
        0.2126 * ch(r) + 0.7152 * ch(g) + 0.0722 * ch(b)
    }

    fn contrast(fg: u32, bg: u32) -> f64 {
        let (l1, l2) = (rel_lum(fg), rel_lum(bg));
        (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
    }

    #[test]
    fn setup_themes_pass_wcag_aa_on_all_text_pairs() {
        for is_light in [false, true] {
            let th = SetupTheme::for_light(is_light);
            for (name, fg) in [
                ("title_text", th.title_text),
                ("sub_text", th.sub_text),
                ("caption_text", th.caption_text),
                ("signal_text", th.signal_text),
                ("err_sub_text", th.err_sub_text),
            ] {
                let ratio = contrast(fg, th.bg);
                assert!(
                    ratio >= 4.5,
                    "SetupTheme(is_light={is_light}) `{name}` contrast {ratio:.2}:1 < 4.5:1"
                );
            }
        }
    }
}
