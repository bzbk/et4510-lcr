//! Embedded front-end assets.
//!
//! The dashboard is a single-page application with no build step; every file is
//! compiled into the binary with `include_str!`, so deploying the GUI means
//! copying exactly one executable.

pub const INDEX: &str = include_str!("../web/index.html");
pub const APP_JS: &str = include_str!("../web/app.js");
pub const APP_CSS: &str = include_str!("../web/app.css");
pub const MANIFEST: &str = include_str!("../web/manifest.webmanifest");
pub const SERVICE_WORKER: &str = include_str!("../web/sw.js");
pub const ICON: &str = include_str!("../web/icon.svg");

/// Maps a request path to an embedded asset and its content type.
pub fn lookup(path: &str) -> Option<(&'static str, &'static str)> {
    let path = path.trim_start_matches('/');
    let path = path.split(['?', '#']).next().unwrap_or(path);
    Some(match path {
        "" | "index.html" => (INDEX, "text/html; charset=utf-8"),
        "app.js" | "app.mjs" => (APP_JS, "text/javascript; charset=utf-8"),
        "app.css" => (APP_CSS, "text/css; charset=utf-8"),
        "manifest.webmanifest" | "manifest.json" => {
            (MANIFEST, "application/manifest+json; charset=utf-8")
        }
        "sw.js" => (SERVICE_WORKER, "text/javascript; charset=utf-8"),
        "icon.svg" => (ICON, "image/svg+xml"),
        "favicon.ico" | "favicon.svg" => (ICON, "image/svg+xml"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serves_every_asset() {
        assert!(lookup("").is_some());
        assert!(lookup("app.js").is_some());
        assert!(lookup("app.css").is_some());
        assert!(lookup("nope.bin").is_none());
        assert!(!INDEX.is_empty());
        assert!(INDEX.contains("<html") || INDEX.contains("<!DOCTYPE"));
    }
}
