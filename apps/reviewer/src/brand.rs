//! All user-facing brand strings live here so a rebrand is a one-file edit.
//! The crate/binary names (`ferncove-review` / `ferncove_review`) are
//! separate build identifiers.

use std::path::PathBuf;

/// Product name shown in the window title, CLI help, ledger and state folder.
pub const APP_NAME: &str = "Ferncove Review";
/// Kept for API/UI compatibility; Ferncove Review is the chosen product name.
pub const WORKING_TITLE: bool = false;
/// Short brand prefix used in prose and generated labels.
pub const BRAND: &str = "Ferncove";
/// CLI binary name shown in usage text.
pub const CLI_BIN: &str = "ferncove-review";
/// Stable application id used in JSON state files.
pub const APP_ID: &str = "ferncove-review";
/// One-line description printed by `--help`.
pub const TAGLINE: &str =
    "Local-only reviewer for Ferncove Recorder bundles (ferncove-bundle and legacy miniagi-collector-bundle v1). Never uploads.";

/// Window / header title.
pub fn window_title() -> String {
    if WORKING_TITLE {
        format!("{APP_NAME} (working title)")
    } else {
        APP_NAME.to_string()
    }
}

/// Name of the per-user state folder (ledger, accepted copies, cache).
pub fn state_dir_name() -> &'static str {
    APP_NAME
}

/// Default reviewer state folder: `%LOCALAPPDATA%\Ferncove\Review\` on
/// Windows, `$HOME/.local/share/Ferncove/Review` elsewhere, temp as a last
/// resort.
pub fn default_state_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        if !local.is_empty() {
            return PathBuf::from(local).join("Ferncove").join("Review");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("Ferncove")
                .join("Review");
        }
    }
    std::env::temp_dir().join("Ferncove-Review")
}

/// Coarse semantic view label. Never call the 48x27 grid a screenshot.
pub const VIEW_LABEL: &str = "Coarse semantic block view (not a screenshot)";
