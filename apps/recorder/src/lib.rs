//! Ferncove Recorder: a small, local-first wrapper around the pinned
//! Luanti/Mineclonia recorder.

pub mod app;
pub mod bundle;
pub mod control;
pub mod export;
pub mod headless;
pub mod model;
pub mod paths;
pub mod process;
pub mod runner;
pub mod session;
pub mod ui;
pub mod validate;
pub mod world;

pub const COLLECTOR_PROTOCOL: u32 = 1;
pub const RECORDER_SCHEMA: u32 = 2;
pub const BUNDLE_FORMAT: u32 = 1;
pub const LUANTI_VERSION: &str = "5.18.1";
pub const MINECLONIA_VERSION: &str = "0.124.1";
pub const BUNDLED_MODS: [&str; 4] = [
    "miniagi_agent",
    "miniagi_bridge",
    "miniagi_recorder",
    "miniagi_collector",
];
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
