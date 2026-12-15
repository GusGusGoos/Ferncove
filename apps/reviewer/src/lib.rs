//! Ferncove Review: local desktop + CLI reviewer for Ferncove Recorder
//! bundles (`ferncove-bundle` v1) and legacy `miniagi-collector-bundle` v1.
//!
//! Design rules:
//! - Never modify a raw bundle or its extracted contents.
//! - Never upload or touch the network.
//! - Fail closed: accept requires valid hashes, passing independent
//!   validation, no critical leak findings and no duplicate/leakage conflict.

pub mod brand;
pub mod bundle;
pub mod cli;
pub mod fixture;
pub mod gui;
pub mod leaks;
pub mod ledger;
pub mod scan;
pub mod util;
pub mod validate;
pub mod view;

pub use scan::{scan_bundle, Eligibility, ScanOutcome, ScanReport};
