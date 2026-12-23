//! Persisted user preferences, onboarding state, and closed-form spring motion channels for
//! `wtm gui` (`#![forbid(unsafe_code)]`).

use std::fs;
use std::path::PathBuf;

use taskgov_sys::{detect_windows_light_theme, detect_windows_ui_vietnamese};

use super::i18n::Locale;
use super::palette::ThemeMode;
use super::spring::{Spring1D, SpringConfig};
use super::theme::GuiView;
use super::GuiOptions;

/// Persisted user appearance & language preferences (`%LOCALAPPDATA%\TaskGov\prefs.ini`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct UiPrefs {
    pub(super) theme: ThemeMode,
    pub(super) locale: Locale,
}

impl UiPrefs {
    fn path() -> Option<PathBuf> {
        std::env::var("LOCALAPPDATA")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .map(|d| d.join("TaskGov").join("prefs.ini"))
    }

    pub(super) fn load_with_overrides(
        theme_override: Option<ThemeMode>,
        lang_override: Option<Locale>,
    ) -> Self {
        let mut theme = if detect_windows_light_theme() {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        let mut locale = if detect_windows_ui_vietnamese() {
            Locale::Vi
        } else {
            Locale::En
        };
        const MAX_PREFS_BYTES: u64 = 4_096;
        if let Some(p) = Self::path() {
            if fs::metadata(&p)
                .map(|m| m.len() <= MAX_PREFS_BYTES)
                .unwrap_or(false)
            {
                if let Ok(raw) = fs::read_to_string(&p) {
                    let parsed = Self::parse_ini(&raw);
                    if let Some(t) = parsed.0 {
                        theme = t;
                    }
                    if let Some(l) = parsed.1 {
                        locale = l;
                    }
                }
            }
        }
        Self {
            theme: theme_override.unwrap_or(theme),
            locale: lang_override.unwrap_or(locale),
        }
    }

    pub(super) fn parse_ini(raw: &str) -> (Option<ThemeMode>, Option<Locale>) {
        let mut theme = None;
        let mut locale = None;
        let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        for line in cleaned.lines() {
            if let Some((k, v)) = line.split_once('=') {
                match k.trim() {
                    "theme" => theme = ThemeMode::parse(v),
                    "lang" => locale = Locale::parse(v),
                    _ => {}
                }
            }
        }
        (theme, locale)
    }

    pub(super) fn encode_ini(self) -> String {
        format!(
            "theme={}\nlang={}\n",
            self.theme.as_str(),
            self.locale.code()
        )
    }

    pub(super) fn save(self) {
        if let Some(p) = Self::path() {
            if let Some(parent) = p.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&p, self.encode_ini());
        }
    }
}

/// Analytical spring physics channels for event-driven 60 Hz UI motion (0% extra idle CPU).
pub(super) struct GuiMotion {
    pub(super) nav_pill_y: Spring1D,
    pub(super) welcome_slide: Spring1D,
    pub(super) ruler_q_hat: Spring1D,
    pub(super) hover_blend: Spring1D,
    pub(super) cpu_bar: Spring1D,
    pub(super) mem_bar: Spring1D,
    pub(super) gpu_bar: Spring1D,
    pub(super) resp_bar: Spring1D,
    pub(super) neko_load: Spring1D,
}

impl GuiMotion {
    pub(super) fn new(
        initial_view: GuiView,
        initial_q_hat: f64,
        initial_cpu: f64,
        initial_mem: f64,
        initial_gpu: f64,
        initial_resp: f64,
    ) -> Self {
        let neko_init = initial_resp.max(initial_cpu * 0.85).clamp(0.0, 1.0);
        Self {
            nav_pill_y: Spring1D::settled(initial_view.nav_pill_y(), SpringConfig::SNAPPY),
            welcome_slide: Spring1D::settled(0.0, SpringConfig::CALM),
            ruler_q_hat: Spring1D::settled(initial_q_hat, SpringConfig::CALM),
            hover_blend: Spring1D::settled(0.0, SpringConfig::HOVER),
            cpu_bar: Spring1D::settled(initial_cpu.clamp(0.0, 1.0), SpringConfig::CALM),
            mem_bar: Spring1D::settled(initial_mem.clamp(0.0, 1.0), SpringConfig::CALM),
            gpu_bar: Spring1D::settled(initial_gpu.clamp(0.0, 1.0), SpringConfig::CALM),
            resp_bar: Spring1D::settled(initial_resp.clamp(0.0, 1.0), SpringConfig::CALM),
            neko_load: Spring1D::settled(neko_init, SpringConfig::CALM),
        }
    }

    pub(super) fn is_active(&self) -> bool {
        !self.nav_pill_y.is_settled()
            || !self.welcome_slide.is_settled()
            || !self.ruler_q_hat.is_settled()
            || !self.hover_blend.is_settled()
            || !self.cpu_bar.is_settled()
            || !self.mem_bar.is_settled()
            || !self.gpu_bar.is_settled()
            || !self.resp_bar.is_settled()
            || !self.neko_load.is_settled()
    }

    pub(super) fn step(&mut self, dt_secs: f64) -> bool {
        let mut moved = false;
        moved |= self.nav_pill_y.advance(dt_secs);
        moved |= self.welcome_slide.advance(dt_secs);
        moved |= self.ruler_q_hat.advance(dt_secs);
        moved |= self.hover_blend.advance(dt_secs);
        moved |= self.cpu_bar.advance(dt_secs);
        moved |= self.mem_bar.advance(dt_secs);
        moved |= self.gpu_bar.advance(dt_secs);
        moved |= self.resp_bar.advance(dt_secs);
        moved |= self.neko_load.advance(dt_secs);
        moved
    }

    /// Updates living gauge targets with a tiny deadband (`>= 0.01`) so steady-state idle ticks
    /// never wake the 60 Hz animation loop unnecessarily.
    pub(super) fn update_live_gauges(
        &mut self,
        animate_summary: bool,
        cpu: f64,
        mem: f64,
        gpu: f64,
        resp: f64,
    ) {
        let c = cpu.clamp(0.0, 1.0);
        let m = mem.clamp(0.0, 1.0);
        let g = gpu.clamp(0.0, 1.0);
        let r = resp.clamp(0.0, 1.0);
        let neko = r.max(c * 0.85).clamp(0.0, 1.0);
        if animate_summary {
            set_if_moved(&mut self.cpu_bar, c, 0.01);
            set_if_moved(&mut self.mem_bar, m, 0.01);
            set_if_moved(&mut self.gpu_bar, g, 0.01);
            set_if_moved(&mut self.resp_bar, r, 0.01);
        } else {
            self.cpu_bar.snap(c);
            self.mem_bar.snap(m);
            self.gpu_bar.snap(g);
            self.resp_bar.snap(r);
        }
        // Quantized to match BrandMark's 1/16 sprite step (0.0625) so sub-step jitter
        // never triggers redundant 60 Hz full-window software-AA repaints.
        set_if_moved(&mut self.neko_load, neko, 0.065);
    }
}

#[inline]
fn set_if_moved(spring: &mut Spring1D, target: f64, deadband: f64) {
    if (spring.value() - target).abs() >= deadband {
        spring.set_target(target);
    }
}

pub(super) fn onboarding_marker_path() -> Option<PathBuf> {
    std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .map(|d| d.join("TaskGov").join("onboarding.done"))
}

pub(super) fn mark_onboarding_complete() {
    if let Some(p) = onboarding_marker_path() {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&p, "1");
    }
}

pub(super) fn should_show_welcome(opts: &GuiOptions) -> bool {
    if opts.welcome {
        return true;
    }
    if opts.headless_ticks > 0 || opts.screenshot.is_some() {
        return false;
    }
    onboarding_marker_path()
        .map(|p| !p.is_file())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_prefs_ini_roundtrip() {
        let p = UiPrefs {
            theme: ThemeMode::Light,
            locale: Locale::Vi,
        };
        let encoded = p.encode_ini();
        let (t, l) = UiPrefs::parse_ini(&format!("\u{feff}{encoded}"));
        assert_eq!(t, Some(ThemeMode::Light));
        assert_eq!(l, Some(Locale::Vi));
    }
}
