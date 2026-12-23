//! Embedded modular offline web console assets (`include_str!`) with opt-in `TASKGOV_WEB_DIR`
//! local hot-reload guarded by strict allowlist + `canonicalize()` containment.

use std::borrow::Cow;
use std::fs;
use std::path::Path;

pub(super) struct WebAsset {
    pub(super) content_type: &'static str,
    pub(super) cache_control: &'static str,
    pub(super) body: Cow<'static, [u8]>,
}

const INDEX_HTML: &str = include_str!("assets/index.html");
const TOKENS_CSS: &str = include_str!("assets/tokens.css");
const LAYOUT_CSS: &str = include_str!("assets/layout.css");
const COMPONENTS_CSS: &str = include_str!("assets/components.css");
const BOOT_JS: &str = include_str!("assets/boot.js");
const DOMAIN_JS: &str = include_str!("assets/domain.js");
const I18N_JS: &str = include_str!("assets/i18n.js");
const STATE_JS: &str = include_str!("assets/state.js");
const CHARTS_JS: &str = include_str!("assets/charts.js");
const VIEWS_MONITOR_JS: &str = include_str!("assets/views_monitor.js");
const VIEWS_SYSTEM_JS: &str = include_str!("assets/views_system.js");
const INSPECTOR_JS: &str = include_str!("assets/inspector.js");
const PALETTE_JS: &str = include_str!("assets/palette.js");
const APP_JS: &str = include_str!("assets/app.js");

/// Resolves an allowlisted web console asset (either `/` -> `"index.html"` or `/assets/<name>`).
/// Returns `None` for any unknown path or traversal attempt (`..`, slashes, backslashes).
pub(super) fn resolve_asset(name: &str) -> Option<WebAsset> {
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return None;
    }
    let (content_type, cache_control, embedded) = match name {
        "index.html" => ("text/html; charset=utf-8", "no-store", INDEX_HTML),
        "tokens.css" => ("text/css; charset=utf-8", "no-cache", TOKENS_CSS),
        "layout.css" => ("text/css; charset=utf-8", "no-cache", LAYOUT_CSS),
        "components.css" => ("text/css; charset=utf-8", "no-cache", COMPONENTS_CSS),
        "boot.js" => ("application/javascript; charset=utf-8", "no-cache", BOOT_JS),
        "domain.js" => (
            "application/javascript; charset=utf-8",
            "no-cache",
            DOMAIN_JS,
        ),
        "i18n.js" => ("application/javascript; charset=utf-8", "no-cache", I18N_JS),
        "state.js" => (
            "application/javascript; charset=utf-8",
            "no-cache",
            STATE_JS,
        ),
        "charts.js" => (
            "application/javascript; charset=utf-8",
            "no-cache",
            CHARTS_JS,
        ),
        "views_monitor.js" => (
            "application/javascript; charset=utf-8",
            "no-cache",
            VIEWS_MONITOR_JS,
        ),
        "views_system.js" => (
            "application/javascript; charset=utf-8",
            "no-cache",
            VIEWS_SYSTEM_JS,
        ),
        "inspector.js" => (
            "application/javascript; charset=utf-8",
            "no-cache",
            INSPECTOR_JS,
        ),
        "palette.js" => (
            "application/javascript; charset=utf-8",
            "no-cache",
            PALETTE_JS,
        ),
        "app.js" => ("application/javascript; charset=utf-8", "no-cache", APP_JS),
        _ => return None,
    };

    if let Ok(dir) = std::env::var("TASKGOV_WEB_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            if let Some(bytes) = load_hot_reload_file(Path::new(trimmed), name) {
                return Some(WebAsset {
                    content_type,
                    cache_control: "no-store",
                    body: Cow::Owned(bytes),
                });
            }
        }
    }

    Some(WebAsset {
        content_type,
        cache_control,
        body: Cow::Borrowed(embedded.as_bytes()),
    })
}

fn load_hot_reload_file(root: &Path, file_name: &str) -> Option<Vec<u8>> {
    let canonical_root = fs::canonicalize(root).ok()?;
    let candidate = canonical_root.join(file_name);
    let canonical_file = fs::canonicalize(candidate).ok()?;
    if !canonical_file.starts_with(&canonical_root) || !canonical_file.is_file() {
        return None;
    }
    fs::read(canonical_file).ok()
}

#[cfg(test)]
mod tests {
    use super::resolve_asset;

    #[test]
    fn allowlist_serves_all_assets_and_blocks_traversal() {
        for name in [
            "index.html",
            "tokens.css",
            "layout.css",
            "components.css",
            "boot.js",
            "domain.js",
            "i18n.js",
            "state.js",
            "charts.js",
            "views_monitor.js",
            "views_system.js",
            "inspector.js",
            "palette.js",
            "app.js",
        ] {
            let asset = resolve_asset(name).expect("allowlisted asset must resolve");
            assert!(!asset.body.is_empty(), "asset {name} must be non-empty");
        }
        assert!(resolve_asset("../mod.rs").is_none());
        assert!(resolve_asset("..\\mod.rs").is_none());
        assert!(resolve_asset("domain.test.mjs").is_none());
        assert!(resolve_asset("nonexistent.js").is_none());
    }
}
