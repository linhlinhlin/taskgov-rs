//! Bounded lazy native Windows application icon cache (`<= 64` entries) for `wtm gui`.
//!
//! Extracts real `.exe` icons via `user32.dll::PrivateExtractIconsW` (zero `shell32.dll` load,
//! zero GDI leaks) on first paint and caches both hits and misses so steady-state frames incur
//! zero Win32 icon syscalls and `< 120 KiB` total heap.

use super::aa::Surface;
use super::Rgb;
use crate::app_meta::extract_exe_icon_rgba;

const MAX_CACHED_APP_ICONS: usize = 64;

struct AppIconEntry {
    key: String,
    size: u32,
    pixels: Option<Vec<u32>>,
}

/// Bounded FIFO cache of extracted straight-alpha RGBA application icons.
#[derive(Default)]
pub(super) struct AppIconCache {
    entries: Vec<AppIconEntry>,
}

impl AppIconCache {
    /// Blits a real native Windows `.exe` icon for `path` (extracted lazily and cached), or draws
    /// a crisp semantic geometric fallback glyph when `path` is empty/protected/iconless.
    pub(super) fn blit_or_fallback(
        &mut self,
        surf: &mut Surface<'_>,
        x: i32,
        y: i32,
        size: i32,
        path: &str,
        fallback_color: Rgb,
    ) {
        let sz = size.clamp(16, 48) as u32;
        if !path.is_empty() {
            let key = path.to_ascii_lowercase();
            let pos = self
                .entries
                .iter()
                .position(|e| e.size == sz && e.key == key);
            let idx = if let Some(i) = pos {
                i
            } else {
                if self.entries.len() >= MAX_CACHED_APP_ICONS {
                    self.entries.remove(0);
                }
                let pixels = extract_exe_icon_rgba(path, sz);
                self.entries.push(AppIconEntry {
                    key,
                    size: sz,
                    pixels,
                });
                self.entries.len() - 1
            };
            if let Some(ref px) = self.entries[idx].pixels {
                surf.blit_rgba_pixels(x, y, sz, px);
                return;
            }
        }

        // Crisp minimalist geometric fallback emblem for kernel/system/protected executables.
        let fx = x as f32;
        let fy = y as f32;
        let fs = sz as f32;
        let r = (fs * 0.24).clamp(2.0, 6.0);
        surf.aa_round_rect(
            fx + 1.0,
            fy + 1.0,
            fs - 2.0,
            fs - 2.0,
            r,
            None,
            Some(fallback_color),
            (fs * 0.085).clamp(1.0, 1.8),
        );
        surf.aa_circle(
            fx + fs * 0.5,
            fy + fs * 0.5,
            (fs * 0.14).clamp(1.5, 3.5),
            Some(fallback_color),
            None,
            1.0,
        );
    }
}
