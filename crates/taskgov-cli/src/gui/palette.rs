//! Art-directed perceptual OKLCH Light & Dark color system for `wtm gui`
//! (`#![forbid(unsafe_code)]`).
//!
//! Computes exact Björn Ottosson OKLCH -> Oklab -> linear sRGB -> sRGB tokens so the native Win32
//! desktop UI and the local Web Console share a single perceptual color grammar:
//! - Dark  ("Obsidian Slate & Warm Lacquer"): deep slate canvas, warm alabaster ink, persimmon signal
//! - Light ("Warm Ceramic Paper & Carbon Ink"): archival ceramic paper, sumi-carbon ink, deep vermilion
//!
//! Automated unit tests enforce WCAG 2.2 AA (`>= 4.5:1`) contrast on every text/background pair in
//! BOTH themes deterministically.

use taskgov_sys::Rgb;

/// User-selectable color theme (`Dark` or `Light`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    Dark,
    Light,
}

impl ThemeMode {
    pub const fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" => Some(Self::Dark),
            "light" => Some(Self::Light),
            _ => None,
        }
    }
}

/// Complete resolved sRGB palette for one theme polarity.
#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub is_dark: bool,
    pub bg_canvas: Rgb,
    pub bg_sidebar: Rgb,
    pub bg_surface: Rgb,
    pub bg_elevated: Rgb,
    pub bg_hover: Rgb,
    pub border_subtle: Rgb,
    pub border_hair: Rgb,
    pub border_strong: Rgb,
    pub ink_primary: Rgb,
    pub ink_secondary: Rgb,
    pub ink_muted: Rgb,
    pub primary_bg: Rgb,
    pub primary_ink: Rgb,
    pub signal_red: Rgb,
    pub signal_btn_bg: Rgb,
    pub signal_red_bg: Rgb,
    pub signal_red_ink: Rgb,
    pub signal_ok: Rgb,
    pub signal_ok_bg: Rgb,
    pub accent_focus: Rgb,
}

/// Converts perceptual OKLCH `(l in 0..=1, c >= 0, h_deg in 0..360)` to clamped 8-bit sRGB.
pub fn oklch_to_rgb(l: f64, c: f64, h_deg: f64) -> Rgb {
    let h_rad = h_deg.to_radians();
    let a = c * h_rad.cos();
    let b = c * h_rad.sin();

    // Oklab -> LMS cube roots -> LMS linear
    let l_ = l + 0.3963377774 * a + 0.2158037573 * b;
    let m_ = l - 0.1055613458 * a - 0.0638541728 * b;
    let s_ = l - 0.0894841775 * a - 1.2914855480 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let r_lin = 4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3;
    let g_lin = -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3;
    let b_lin = -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3;

    Rgb(
        linear_to_srgb_u8(r_lin),
        linear_to_srgb_u8(g_lin),
        linear_to_srgb_u8(b_lin),
    )
}

fn linear_to_srgb_u8(v: f64) -> u8 {
    let c = v.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Linearly interpolates two sRGB colors by `t in 0.0..=1.0` for smooth hover/spring fades.
pub fn blend_rgb(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let f = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (f64::from(x) + (f64::from(y) - f64::from(x)) * f)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Rgb(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
}

impl ThemePalette {
    /// Returns the curated OKLCH-derived palette for `mode`.
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                is_dark: true,
                bg_canvas: oklch_to_rgb(0.148, 0.009, 262.0),
                bg_sidebar: oklch_to_rgb(0.172, 0.010, 262.0),
                bg_surface: oklch_to_rgb(0.194, 0.011, 262.0),
                bg_elevated: oklch_to_rgb(0.236, 0.012, 262.0),
                bg_hover: oklch_to_rgb(0.214, 0.011, 262.0),
                border_subtle: oklch_to_rgb(0.230, 0.009, 262.0),
                border_hair: oklch_to_rgb(0.258, 0.010, 262.0),
                border_strong: oklch_to_rgb(0.355, 0.013, 262.0),
                ink_primary: oklch_to_rgb(0.955, 0.006, 85.0),
                ink_secondary: oklch_to_rgb(0.775, 0.008, 260.0),
                ink_muted: oklch_to_rgb(0.655, 0.010, 260.0),
                primary_bg: oklch_to_rgb(0.955, 0.006, 85.0),
                primary_ink: oklch_to_rgb(0.148, 0.009, 262.0),
                signal_red: oklch_to_rgb(0.680, 0.190, 27.0),
                signal_btn_bg: oklch_to_rgb(0.545, 0.205, 27.0),
                signal_red_bg: oklch_to_rgb(0.240, 0.060, 27.0),
                signal_red_ink: oklch_to_rgb(0.994, 0.002, 85.0),
                signal_ok: oklch_to_rgb(0.745, 0.138, 158.0),
                signal_ok_bg: oklch_to_rgb(0.230, 0.044, 158.0),
                accent_focus: oklch_to_rgb(0.700, 0.140, 250.0),
            },
            ThemeMode::Light => Self {
                is_dark: false,
                bg_canvas: oklch_to_rgb(0.978, 0.005, 85.0),
                bg_sidebar: oklch_to_rgb(0.948, 0.007, 85.0),
                bg_surface: oklch_to_rgb(0.996, 0.002, 85.0),
                bg_elevated: oklch_to_rgb(0.922, 0.008, 85.0),
                bg_hover: oklch_to_rgb(0.938, 0.007, 85.0),
                border_subtle: oklch_to_rgb(0.918, 0.007, 85.0),
                border_hair: oklch_to_rgb(0.892, 0.008, 85.0),
                border_strong: oklch_to_rgb(0.775, 0.011, 85.0),
                ink_primary: oklch_to_rgb(0.195, 0.014, 262.0),
                ink_secondary: oklch_to_rgb(0.390, 0.014, 262.0),
                ink_muted: oklch_to_rgb(0.495, 0.012, 262.0),
                primary_bg: oklch_to_rgb(0.210, 0.015, 262.0),
                primary_ink: oklch_to_rgb(0.988, 0.003, 85.0),
                signal_red: oklch_to_rgb(0.515, 0.200, 27.0),
                signal_btn_bg: oklch_to_rgb(0.515, 0.200, 27.0),
                signal_red_bg: oklch_to_rgb(0.942, 0.028, 27.0),
                signal_red_ink: oklch_to_rgb(0.995, 0.002, 85.0),
                signal_ok: oklch_to_rgb(0.455, 0.125, 158.0),
                signal_ok_bg: oklch_to_rgb(0.940, 0.028, 158.0),
                accent_focus: oklch_to_rgb(0.495, 0.165, 252.0),
            },
        }
    }
}

/// Computes exact WCAG 2.2 relative luminance for an 8-bit sRGB color.
#[cfg(test)]
fn relative_luminance(c: Rgb) -> f64 {
    let ch = |u: u8| {
        let s = f64::from(u) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c.0) + 0.7152 * ch(c.1) + 0.0722 * ch(c.2)
}

/// Computes exact WCAG 2.2 contrast ratio (`1.0..=21.0`).
#[cfg(test)]
fn wcag_contrast(a: Rgb, b: Rgb) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_aa(label: &str, fg: Rgb, bg: Rgb) {
        let cr = wcag_contrast(fg, bg);
        assert!(
            cr >= 4.5,
            "WCAG 2.2 AA contrast failed for {label}: {cr:.2}:1 (< 4.5:1) fg={fg:?} bg={bg:?}"
        );
    }

    #[test]
    fn dark_and_light_palettes_pass_wcag_aa_on_all_text_pairs() {
        for (name, mode) in [("dark", ThemeMode::Dark), ("light", ThemeMode::Light)] {
            let p = ThemePalette::for_mode(mode);
            assert_aa(
                &format!("{name}:primary/canvas"),
                p.ink_primary,
                p.bg_canvas,
            );
            assert_aa(
                &format!("{name}:primary/surface"),
                p.ink_primary,
                p.bg_surface,
            );
            assert_aa(
                &format!("{name}:primary/elevated"),
                p.ink_primary,
                p.bg_elevated,
            );
            assert_aa(
                &format!("{name}:secondary/canvas"),
                p.ink_secondary,
                p.bg_canvas,
            );
            assert_aa(
                &format!("{name}:secondary/sidebar"),
                p.ink_secondary,
                p.bg_sidebar,
            );
            assert_aa(&format!("{name}:muted/canvas"), p.ink_muted, p.bg_canvas);
            assert_aa(&format!("{name}:muted/sidebar"), p.ink_muted, p.bg_sidebar);
            assert_aa(&format!("{name}:muted/surface"), p.ink_muted, p.bg_surface);
            assert_aa(&format!("{name}:primary_btn"), p.primary_ink, p.primary_bg);
            assert_aa(
                &format!("{name}:signal_btn"),
                p.signal_red_ink,
                p.signal_btn_bg,
            );
            assert_aa(
                &format!("{name}:signal_text_surface"),
                p.signal_red,
                p.bg_surface,
            );
            assert_aa(
                &format!("{name}:signal_badge"),
                p.signal_red,
                p.signal_red_bg,
            );
            assert_aa(&format!("{name}:ok_badge"), p.signal_ok, p.signal_ok_bg);
        }
    }
}
