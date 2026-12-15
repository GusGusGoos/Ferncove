//! Independent validation of a bundle's take and comparison against the
//! bundle's own `validation/report.json` and `manifest.json` summaries.
//!
//! This is a clean-room re-implementation of the core `dataset check` rules
//! (schema 2 rows, tick order, action ranges + control agreement, view RLE
//! contract, slot alignment, gaps vs dropped) plus the collector's 48x27 view
//! contract. It is deliberately labelled an independent subset: it does not
//! call the agent validator, and passing it is not proof of data quality.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::leaks::{self, Collector, LeakPart, LeakReport, Severity};
use crate::util::{read_capped_to_string, strip_bom};
use crate::view::{decode_view_rle, validate_view_rle_fast, PreviewFrame};

pub const RECORDER_SCHEMA: u64 = 2;
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
pub const MAX_META_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_REPORT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_STORED_ERRORS: usize = 200;
pub const MAX_PREVIEW_FRAMES: usize = 8;
pub const MAX_TRACKED_TYPES: usize = 4096;
pub const DEFAULT_TICK_HZ: f64 = 20.0;
pub const VALIDATOR_SCOPE: &str = "independent re-implementation of dataset-check rules for schema-2 rows + 48x27 rle2_v1 view contract; not the agent's validator binary";

/// Action histograms over every row with a valid-range action.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionDist {
    /// 0 stop, 1 forward, 2 back, 3 left, 4 right.
    pub mv: [u64; 5],
    /// 0..8 = yaw step -4..+4.
    pub yaw: [u64; 9],
    /// 0..4 = pitch step -2..+2.
    pub pitch: [u64; 5],
    /// Button bit counts: jump, sneak, sprint, dig, place.
    pub buttons: [u64; 5],
    /// 0 keep, 1..9 hotbar.
    pub slot: [u64; 10],
    pub distinct_codes: usize,
}

impl ActionDist {
    pub fn total(&self) -> u64 {
        self.mv.iter().sum()
    }
}

/// Heuristic data-quality alert. Alerts are advisory only: they never change
/// `passed`, eligibility, blockers or acceptance rules.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct QualityAlert {
    /// Stable machine-readable code (e.g. `frequent_deaths`, `long_idle_stretch`).
    pub code: String,
    pub message: String,
}

/// Additive, grounded gameplay-quality signals computed from existing row
/// fields during the single validation pass. Missing fields in older/legacy
/// bundles simply contribute zero, never an alert by themselves.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct QualitySignals {
    /// Rows where `br_flags.dead == true` or `hp <= 0`.
    pub dead_rows: u64,
    /// Rows that are dead while the previous row was alive (first row dead counts).
    pub death_events: u64,
    /// Rows with no movement/look/interaction controls, look deltas or hotbar switch.
    pub idle_rows: u64,
    /// Longest consecutive idle row run.
    pub longest_idle_run: u64,
    /// Transitions between valid-action rows with a different action tuple.
    pub action_change_rows: u64,
    /// Longest run of identical valid action tuples.
    pub longest_same_action_run: u64,
    /// Reversals of non-zero yaw step direction between valid-action rows.
    pub yaw_reversals: u64,
    /// Consecutive positional rows whose 3-D displacement exceeds 64 blocks.
    pub position_jumps: u64,
    /// Changes of `br_dimension` between consecutive rows that both carry it.
    pub dimension_changes: u64,
    /// Deterministic heuristic alerts derived from the counters above.
    pub alerts: Vec<QualityAlert>,
}

pub const QUALITY_IDLE_RUN_TICKS: u64 = 200;
pub const QUALITY_DEATH_EVENTS: u64 = 3;
pub const QUALITY_POSITION_JUMPS: u64 = 3;
pub const QUALITY_DIMENSION_CHANGES: u64 = 10;

// ---- mergeable quality accumulator (one per shard, merged in shard order) ----

#[derive(Clone, Debug, Default)]
struct QualityAcc {
    rows: u64,
    // deaths
    dead_rows: u64,
    death_edges: u64,
    first_dead: Option<bool>,
    last_dead: Option<bool>,
    // idle runs
    idle_rows: u64,
    idle_max_run: u64,
    idle_prefix_run: u64,
    idle_suffix_run: u64,
    // valid-action sequence
    action_rows: u64,
    action_changes: u64,
    action_max_run: u64,
    action_prefix_run: u64,
    action_suffix_run: u64,
    action_first: Option<u32>,
    action_last: Option<u32>,
    // yaw direction runs (zero yaw steps ignored)
    yaw_reversals: u64,
    yaw_first_sign: Option<i8>,
    yaw_last_sign: Option<i8>,
    // position / dimension transition chains
    position_jumps: u64,
    first_pos: Option<[f64; 3]>,
    last_pos: Option<[f64; 3]>,
    dimension_changes: u64,
    first_dim: Option<String>,
    last_dim: Option<String>,
}

impl QualityAcc {
    #[allow(clippy::too_many_arguments)]
    fn observe(
        &mut self,
        dead: bool,
        idle: bool,
        action_code: Option<u32>,
        yaw_sign: Option<i8>,
        pos: Option<[f64; 3]>,
        dim: Option<&str>,
    ) {
        let prev_rows = self.rows;
        self.rows += 1;

        // Death state / rising edges. A dead first row counts as an event so
        // the result does not depend on how rows are split across shards.
        if prev_rows == 0 {
            self.first_dead = Some(dead);
            if dead {
                self.death_edges += 1;
            }
        } else if self.last_dead == Some(false) && dead {
            self.death_edges += 1;
        }
        if dead {
            self.dead_rows += 1;
        }
        self.last_dead = Some(dead);

        // Idle run length.
        if idle {
            self.idle_rows += 1;
            self.idle_suffix_run += 1;
            self.idle_max_run = self.idle_max_run.max(self.idle_suffix_run);
            if prev_rows == 0 || self.idle_prefix_run == prev_rows {
                self.idle_prefix_run += 1;
            }
        } else {
            self.idle_suffix_run = 0;
        }

        // Identical-action runs over valid-action rows only.
        if let Some(code) = action_code {
            if self.action_rows == 0 {
                self.action_first = Some(code);
                self.action_prefix_run = 1;
                self.action_suffix_run = 1;
                self.action_max_run = 1;
            } else {
                let same = self.action_last == Some(code);
                if same {
                    self.action_suffix_run += 1;
                    if self.action_prefix_run == self.action_rows {
                        self.action_prefix_run += 1;
                    }
                    self.action_max_run = self.action_max_run.max(self.action_suffix_run);
                } else {
                    self.action_changes += 1;
                    self.action_suffix_run = 1;
                }
            }
            self.action_last = Some(code);
            self.action_rows += 1;
        }

        // Yaw direction reversals (ignore centre/zero yaw steps).
        if let Some(sign) = yaw_sign {
            if self.yaw_first_sign.is_none() {
                self.yaw_first_sign = Some(sign);
            } else if let Some(prev) = self.yaw_last_sign {
                if prev != sign {
                    self.yaw_reversals += 1;
                }
            }
            self.yaw_last_sign = Some(sign);
        }

        // Position jumps (> 64 blocks between consecutive rows with finite pos).
        match pos {
            Some(p) => {
                if prev_rows == 0 {
                    self.first_pos = Some(p);
                }
                if let Some(prev) = self.last_pos {
                    let dx = p[0] - prev[0];
                    let dy = p[1] - prev[1];
                    let dz = p[2] - prev[2];
                    if dx * dx + dy * dy + dz * dz > 64.0 * 64.0 {
                        self.position_jumps += 1;
                    }
                }
                self.last_pos = Some(p);
            }
            None => {
                self.last_pos = None;
            }
        }

        // Dimension transitions (consecutive rows that both carry br_dimension).
        match dim {
            Some(d) => {
                if prev_rows == 0 {
                    self.first_dim = Some(d.to_string());
                }
                match &self.last_dim {
                    Some(prev) if prev == d => {}
                    Some(_) => {
                        self.dimension_changes += 1;
                        self.last_dim = Some(d.to_string());
                    }
                    None => {
                        self.last_dim = Some(d.to_string());
                    }
                }
            }
            None => {
                self.last_dim = None;
            }
        }
    }

    fn merge(&mut self, part: &QualityAcc) {
        if part.rows == 0 {
            return;
        }
        let rows_before = self.rows;

        // Death edges across the shard boundary. `part.death_edges` counts a
        // dead first row unconditionally; when concatenating after another
        // part, replace that unconditional event with the real boundary edge.
        if rows_before == 0 {
            self.death_edges += part.death_edges;
            self.first_dead = part.first_dead;
        } else {
            let part_first_dead = part.first_dead == Some(true);
            let boundary_edge = self.last_dead == Some(false) && part_first_dead;
            self.death_edges += part.death_edges - u64::from(part_first_dead)
                + u64::from(boundary_edge);
        }
        self.dead_rows += part.dead_rows;
        self.last_dead = part.last_dead;

        // Idle runs.
        self.idle_rows += part.idle_rows;
        self.idle_max_run = self.idle_max_run.max(part.idle_max_run);
        if rows_before > 0 {
            self.idle_max_run = self
                .idle_max_run
                .max(self.idle_suffix_run + part.idle_prefix_run);
        }
        if rows_before == 0 {
            self.idle_prefix_run = part.idle_prefix_run;
        } else if self.idle_prefix_run == rows_before {
            self.idle_prefix_run = rows_before + part.idle_prefix_run;
        }
        if part.idle_prefix_run == part.rows {
            self.idle_suffix_run += part.rows;
        } else {
            self.idle_suffix_run = part.idle_suffix_run;
        }

        // Action runs (valid-action rows only).
        if part.action_rows > 0 {
            if self.action_rows == 0 {
                self.action_changes = part.action_changes;
                self.action_max_run = part.action_max_run;
                self.action_prefix_run = part.action_prefix_run;
                self.action_suffix_run = part.action_suffix_run;
                self.action_first = part.action_first;
                self.action_last = part.action_last;
                self.action_rows = part.action_rows;
            } else {
                let same_boundary = self.action_last == part.action_first;
                if !same_boundary {
                    self.action_changes += 1;
                }
                self.action_changes += part.action_changes;
                self.action_max_run = self.action_max_run.max(part.action_max_run);
                if same_boundary {
                    self.action_max_run = self
                        .action_max_run
                        .max(self.action_suffix_run + part.action_prefix_run);
                    if self.action_prefix_run == self.action_rows {
                        self.action_prefix_run = self.action_rows + part.action_prefix_run;
                    }
                    if part.action_prefix_run == part.action_rows {
                        self.action_suffix_run += part.action_rows;
                    } else {
                        self.action_suffix_run = part.action_suffix_run;
                    }
                } else {
                    self.action_suffix_run = part.action_suffix_run;
                }
                self.action_last = part.action_last;
                self.action_rows += part.action_rows;
            }
        }

        // Yaw sign reversals across the boundary.
        self.yaw_reversals += part.yaw_reversals;
        if let Some(b) = part.yaw_first_sign {
            if let Some(a) = self.yaw_last_sign {
                if a != b {
                    self.yaw_reversals += 1;
                }
            }
            if self.yaw_first_sign.is_none() {
                self.yaw_first_sign = Some(b);
            }
            self.yaw_last_sign = part.yaw_last_sign;
        }

        // Position jump across the shard boundary.
        self.position_jumps += part.position_jumps;
        if rows_before == 0 {
            self.first_pos = part.first_pos;
        } else if let (Some(a), Some(b)) = (self.last_pos, part.first_pos) {
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let dz = b[2] - a[2];
            if dx * dx + dy * dy + dz * dz > 64.0 * 64.0 {
                self.position_jumps += 1;
            }
        }
        self.last_pos = part.last_pos;

        // Dimension transition across the shard boundary.
        self.dimension_changes += part.dimension_changes;
        if rows_before == 0 {
            self.first_dim = part.first_dim.clone();
        } else if let (Some(a), Some(b)) = (&self.last_dim, &part.first_dim) {
            if a != b {
                self.dimension_changes += 1;
            }
        }
        self.last_dim = part.last_dim.clone();

        self.rows = rows_before + part.rows;
    }

    fn finish(self, rows: u64, valid_action_rows: u64, distinct_codes: usize) -> QualitySignals {
        let mut alerts = Vec::new();
        if self.death_edges >= QUALITY_DEATH_EVENTS
            || (rows >= 100 && self.dead_rows * 100 >= rows * 5)
        {
            alerts.push(QualityAlert {
                code: "frequent_deaths".into(),
                message: format!(
                    "{} death transition(s), {} dead row(s); check for repeated deaths or suicide farming",
                    self.death_edges, self.dead_rows
                ),
            });
        }
        if self.idle_max_run >= QUALITY_IDLE_RUN_TICKS
            || (rows >= 200 && self.idle_rows * 100 >= rows * 25)
        {
            alerts.push(QualityAlert {
                code: "long_idle_stretch".into(),
                message: format!(
                    "{} idle row(s), longest idle run {} row(s); check for AFK or stalled input",
                    self.idle_rows, self.idle_max_run
                ),
            });
        }
        if valid_action_rows >= 200
            && (self.action_max_run * 100 >= valid_action_rows * 90 || distinct_codes <= 1)
        {
            alerts.push(QualityAlert {
                code: "repetitive_action".into(),
                message: format!(
                    "longest identical-action run {} of {} valid-action row(s); check for macro/replay or spam",
                    self.action_max_run, valid_action_rows
                ),
            });
        }
        if rows >= 200 && self.yaw_reversals * 100 >= rows * 50 {
            alerts.push(QualityAlert {
                code: "rapid_yaw_flailing".into(),
                message: format!(
                    "{} yaw direction reversal(s) across {} row(s); check for random flailing",
                    self.yaw_reversals, rows
                ),
            });
        }
        if self.position_jumps >= QUALITY_POSITION_JUMPS {
            alerts.push(QualityAlert {
                code: "position_jumps".into(),
                message: format!(
                    "{} position jump(s) over 64 blocks; check for teleports, edits or glitches",
                    self.position_jumps
                ),
            });
        }
        if self.dimension_changes >= QUALITY_DIMENSION_CHANGES {
            alerts.push(QualityAlert {
                code: "frequent_dimension_changes".into(),
                message: format!(
                    "{} dimension change(s); check for portal loops or world hopping",
                    self.dimension_changes
                ),
            });
        }
        QualitySignals {
            dead_rows: self.dead_rows,
            death_events: self.death_edges,
            idle_rows: self.idle_rows,
            longest_idle_run: self.idle_max_run,
            action_change_rows: self.action_changes,
            longest_same_action_run: self.action_max_run,
            yaw_reversals: self.yaw_reversals,
            position_jumps: self.position_jumps,
            dimension_changes: self.dimension_changes,
            alerts,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Disagreement {
    pub source: String,
    pub field: String,
    pub reported: String,
    pub computed: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConsistencyReport {
    pub checked_report_json: bool,
    pub checked_manifest_validation: bool,
    pub checked_manifest_take: bool,
    pub disagreements: Vec<Disagreement>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ValidationReport {
    pub passed: bool,
    pub quality: String,
    pub rows: u64,
    pub ticks: u64,
    pub duration_s: f64,
    pub shards: usize,
    pub dropped: u64,
    pub state_errors: u64,
    pub write_errors: u64,
    pub views: u64,
    pub cubes: u64,
    pub view_state_ok: u64,
    pub view_pct: f64,
    pub cube_pct: f64,
    pub view_state_pct: f64,
    pub moving_rows: u64,
    pub looking_rows: u64,
    pub jump_rows: u64,
    pub dig_rows: u64,
    pub place_rows: u64,
    pub slot_rows: u64,
    pub palette_ids: Vec<u32>,
    pub entity_types: Vec<String>,
    pub item_types: Vec<String>,
    pub inventory_stacks: u64,
    pub bytes: u64,
    pub bytes_per_row: f64,
    pub projected_10h_bytes: f64,
    pub tick_gaps: u64,
    pub gap_ticks: u64,
    pub errors: Vec<String>,
    pub errors_dropped: u64,
    pub warnings: Vec<String>,
    pub action_dist: ActionDist,
    /// Additive gameplay-quality signals (never affect `passed`/eligibility).
    #[serde(default)]
    pub quality_signals: QualitySignals,
    pub tick_hz: f64,
    pub meta_take_uid: Option<String>,
    pub meta_finalized: Option<bool>,
    pub consistency: ConsistencyReport,
    pub validator_scope: String,
}

impl Default for ValidationReport {
    fn default() -> Self {
        Self {
            passed: false,
            quality: String::new(),
            rows: 0,
            ticks: 0,
            duration_s: 0.0,
            shards: 0,
            dropped: 0,
            state_errors: 0,
            write_errors: 0,
            views: 0,
            cubes: 0,
            view_state_ok: 0,
            view_pct: 0.0,
            cube_pct: 0.0,
            view_state_pct: 0.0,
            moving_rows: 0,
            looking_rows: 0,
            jump_rows: 0,
            dig_rows: 0,
            place_rows: 0,
            slot_rows: 0,
            palette_ids: Vec::new(),
            entity_types: Vec::new(),
            item_types: Vec::new(),
            inventory_stacks: 0,
            bytes: 0,
            bytes_per_row: 0.0,
            projected_10h_bytes: 0.0,
            tick_gaps: 0,
            gap_ticks: 0,
            errors: Vec::new(),
            errors_dropped: 0,
            warnings: Vec::new(),
            action_dist: ActionDist::default(),
            quality_signals: QualitySignals::default(),
            tick_hz: DEFAULT_TICK_HZ,
            meta_take_uid: None,
            meta_finalized: None,
            consistency: ConsistencyReport::default(),
            validator_scope: VALIDATOR_SCOPE.to_string(),
        }
    }
}

/// Independent validation result plus decoded preview frames (first 8 eye
/// frames) that are not repeated in the serialized report.
#[derive(Clone, Debug)]
pub struct ValidationOutput {
    pub report: ValidationReport,
    pub preview: Vec<PreviewFrame>,
}

#[derive(Clone, Debug, Default)]
struct Meta {
    loaded: bool,
    take_uid: Option<String>,
    quality: String,
    ticks: u64,
    dropped: u64,
    shards: usize,
    write_errors: u64,
    state_errors: u64,
    tick_hz: f64,
    eye_hz: f64,
    vox16_hz: f64,
    finalized: Option<bool>,
    recovered: bool,
}

struct Errors {
    list: Vec<String>,
    dropped: u64,
}

impl Errors {
    fn new() -> Self {
        Self {
            list: Vec::new(),
            dropped: 0,
        }
    }
    fn push(&mut self, msg: String) {
        if self.list.len() < MAX_STORED_ERRORS {
            self.list.push(msg);
        } else {
            self.dropped += 1;
        }
    }
    fn total(&self) -> u64 {
        self.list.len() as u64 + self.dropped
    }
}

fn finite(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|f| f.is_finite())
}

fn controls_bool(controls: Option<&serde_json::Map<String, Value>>, key: &str) -> bool {
    controls
        .and_then(|c| c.get(key))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Same factorisation as the recorder's `derive_action` in dataset.rs.
fn derive_action(
    controls: Option<&serde_json::Map<String, Value>>,
    dyaw: f64,
    dpitch: f64,
) -> (u8, u8, u8, u8) {
    let up = controls_bool(controls, "up");
    let down = controls_bool(controls, "down");
    let left = controls_bool(controls, "left");
    let right = controls_bool(controls, "right");
    let mv = if up && !down {
        1
    } else if down && !up {
        2
    } else if left && !right {
        3
    } else if right && !left {
        4
    } else {
        0
    };
    let yaw = (((dyaw / 0.02).round() as i32).clamp(-4, 4) + 4) as u8;
    let pitch = (((dpitch / 0.02).round() as i32).clamp(-2, 2) + 2) as u8;
    let mut buttons = 0u8;
    if controls_bool(controls, "jump") {
        buttons |= 1;
    }
    if controls_bool(controls, "sneak") {
        buttons |= 2;
    }
    if controls_bool(controls, "aux1") || controls_bool(controls, "sprint") {
        buttons |= 4;
    }
    if controls_bool(controls, "dig") {
        buttons |= 8;
    }
    if controls_bool(controls, "place") {
        buttons |= 16;
    }
    (mv, yaw, pitch, buttons)
}

fn parse_meta(work_dir: &Path, errors: &mut Errors) -> Meta {
    let mut meta = Meta {
        tick_hz: DEFAULT_TICK_HZ,
        eye_hz: 5.0,
        vox16_hz: 5.0,
        ..Meta::default()
    };
    let path = work_dir.join("take").join("meta.json");
    let text = match read_capped_to_string(&path, MAX_META_BYTES) {
        Ok(t) => t,
        Err(_) => {
            errors.push("take/meta.json: missing, unreadable or above the size cap".into());
            return meta;
        }
    };
    let value: Value = match serde_json::from_str(strip_bom(&text)) {
        Ok(v) => v,
        Err(e) => {
            errors.push(format!("take/meta.json: parse error: {e}"));
            return meta;
        }
    };
    let Some(obj) = value.as_object() else {
        errors.push("take/meta.json: not a JSON object".into());
        return meta;
    };
    meta.loaded = true;

    let schema = obj.get("schema").and_then(Value::as_u64);
    if schema != Some(RECORDER_SCHEMA) {
        errors.push(format!(
            "take/meta.json: recorder schema {schema:?} (want {RECORDER_SCHEMA})"
        ));
    }
    let uid = obj
        .get("take_uid")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    if uid.is_none() {
        errors.push("take/meta.json: take_uid is missing or empty".into());
    }
    if let (Some(u), Some(t)) = (
        &uid,
        obj.get("take")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty()),
    ) {
        if u != t {
            errors.push("take/meta.json: take differs from take_uid".into());
        }
    }
    meta.take_uid = uid;

    let quality = obj
        .get("quality")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if quality.trim().is_empty() {
        errors.push("take/meta.json: quality is missing or empty".into());
    }
    meta.quality = quality;

    fn opt_u64(
        obj: &serde_json::Map<String, Value>,
        key: &str,
        errors: &mut Errors,
        default: u64,
    ) -> u64 {
        match obj.get(key) {
            None | Some(Value::Null) => default,
            Some(v) => match v.as_u64() {
                Some(n) => n,
                None => {
                    errors.push(format!("take/meta.json: {key} is not an unsigned integer"));
                    default
                }
            },
        }
    }
    fn opt_f64(
        obj: &serde_json::Map<String, Value>,
        key: &str,
        errors: &mut Errors,
        default: f64,
    ) -> f64 {
        match obj.get(key) {
            None | Some(Value::Null) => default,
            Some(v) => match finite(Some(v)) {
                Some(n) => n,
                None => {
                    errors.push(format!("take/meta.json: {key} is not a finite number"));
                    default
                }
            },
        }
    }

    meta.ticks = opt_u64(obj, "ticks", errors, 0);
    meta.dropped = opt_u64(obj, "dropped", errors, 0);
    meta.shards = opt_u64(obj, "shards", errors, 0) as usize;
    meta.write_errors = opt_u64(obj, "write_errors", errors, 0);
    meta.state_errors = opt_u64(obj, "state_errors", errors, 0);
    let raw_hz = opt_f64(obj, "tick_hz", errors, 0.0);
    meta.tick_hz = if raw_hz > 0.0 { raw_hz } else { DEFAULT_TICK_HZ };
    meta.eye_hz = opt_f64(obj, "eye_hz", errors, 5.0);
    meta.vox16_hz = opt_f64(obj, "vox16_hz", errors, 5.0);
    meta.finalized = match obj.get("finalized") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => {
            errors.push("take/meta.json: finalized is not a boolean".into());
            None
        }
    };
    if meta.finalized == Some(false) {
        errors.push("take/meta.json: finalized is false (take was not finalized)".into());
    }
    meta.recovered = obj
        .get("recovered")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    meta
}

fn list_shards(take_dir: &Path, errors: &mut Errors) -> Vec<(usize, PathBuf)> {
    let mut out = Vec::new();
    let rd = match fs::read_dir(take_dir) {
        Ok(r) => r,
        Err(_) => {
            errors.push("take/: directory is missing or unreadable".into());
            return out;
        }
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Ok(n) = stem.parse::<usize>() else {
            continue;
        };
        out.push((n, path));
    }
    out.sort_by_key(|(n, _)| *n);
    if out.is_empty() {
        errors.push("take/ holds no .jsonl shards".into());
    }
    for (i, (n, _)) in out.iter().enumerate() {
        if *n != i + 1 {
            errors.push(format!(
                "shard numbering jumps: expected {}, found {n}",
                i + 1
            ));
            break;
        }
    }
    out
}

#[derive(Default)]
struct TypeTracker {
    set: BTreeSet<String>,
    order: Vec<String>,
}

impl TypeTracker {
    fn track(&mut self, name: &str) {
        if name.is_empty() || self.order.len() >= MAX_TRACKED_TYPES {
            return;
        }
        if !self.set.contains(name) {
            let owned = name.to_string();
            self.set.insert(owned.clone());
            self.order.push(owned);
        }
    }

    fn merge(&mut self, order: &[String]) {
        for name in order {
            if self.order.len() >= MAX_TRACKED_TYPES {
                break;
            }
            if !self.set.contains(name) {
                self.set.insert(name.clone());
                self.order.push(name.clone());
            }
        }
        // `order` only feeds later merges and sorting; `set` is the final sorted view.
    }
}

fn check_inventory(
    inv: &Value,
    file_label: &str,
    line_no: u64,
    errors: &mut Errors,
    items_out: &mut TypeTracker,
) -> u64 {
    let Some(obj) = inv.as_object() else {
        errors.push(format!("{file_label}:{line_no}: inventory_v2 is not an object"));
        return 0;
    };
    let main_size = obj.get("main_size").and_then(Value::as_u64).unwrap_or(0);
    let craft_size = obj.get("craft_size").and_then(Value::as_u64).unwrap_or(0);
    if main_size > 0 && main_size != 36 {
        errors.push(format!("{file_label}:{line_no}: main_size {main_size} (want 36)"));
    }
    if craft_size > 0 && craft_size != 9 {
        errors.push(format!("{file_label}:{line_no}: craft_size {craft_size} (want 9)"));
    }
    let mut stacks = 0u64;
    for (list, size) in [
        ("main", main_size),
        ("craft", craft_size),
        ("armor", 5),
        ("offhand", 1),
        ("hand", 1),
    ] {
        let items: &[Value] = match obj.get(list) {
            None | Some(Value::Null) => &[],
            Some(Value::Array(a)) => a.as_slice(),
            Some(_) => {
                errors.push(format!(
                    "{file_label}:{line_no}: inventory_v2.{list} is neither an array nor null"
                ));
                &[]
            }
        };
        for item in items {
            stacks += 1;
            let Some(io) = item.as_object() else {
                errors.push(format!("{file_label}:{line_no}: {list} stack is not an object"));
                continue;
            };
            let name = io.get("item").and_then(Value::as_str).unwrap_or("");
            let count = io.get("count").and_then(Value::as_u64).unwrap_or(0);
            let slot = io.get("slot").and_then(Value::as_u64).unwrap_or(0);
            if name.is_empty() || count == 0 {
                errors.push(format!(
                    "{file_label}:{line_no}: empty {list} stack at slot {slot}"
                ));
            }
            if size > 0 && (slot == 0 || slot > size) {
                errors.push(format!(
                    "{file_label}:{line_no}: {list} slot {slot} outside 1..={size}"
                ));
            }
            items_out.track(name);
        }
    }
    stacks
}

/// Validate vox16 RLE. Returns `(tick, decode_result)`.
fn validate_vox16(v: &Value) -> (u64, Result<(), String>) {
    let Some(obj) = v.as_object() else {
        return (0, Err("vox16 is not an object".into()));
    };
    let tick = obj.get("tick").and_then(Value::as_u64).unwrap_or(0);
    let dim = obj.get("dim").and_then(Value::as_u64).unwrap_or(0);
    if dim == 0 {
        return (tick, Err("vox16 has dim 0".into()));
    }
    if dim > 64 {
        return (tick, Err(format!("vox16 dim {dim} is unreasonably large")));
    }
    let want = (dim as usize)
        .checked_mul(dim as usize)
        .and_then(|n| n.checked_mul(dim as usize));
    let Some(want) = want else {
        return (tick, Err("vox16 dim overflows".into()));
    };
    let Some(runs) = obj.get("runs").and_then(Value::as_array) else {
        return (tick, Err("vox16 runs is missing or not an array".into()));
    };
    if runs.len() % 2 != 0 {
        return (tick, Err(format!("vox16 runs length {} is odd", runs.len())));
    }
    let mut out = 0usize;
    for pair in runs.chunks_exact(2) {
        let count = pair[0].as_i64();
        let id = pair[1].as_i64();
        let (Some(count), Some(id)) = (count, id) else {
            return (tick, Err("vox16 runs holds a non-integer".into()));
        };
        if id < 0 {
            return (tick, Err(format!("vox16 negative id {id}")));
        }
        if count < 0 {
            return (tick, Err(format!("vox16 negative count {count}")));
        }
        let count = count as usize;
        if count > want - out {
            return (tick, Err(format!("vox16 RLE overruns {want} cells")));
        }
        out += count;
    }
    if out != want {
        return (tick, Err(format!("vox16 RLE sum {out} != {want}")));
    }
    (tick, Ok(()))
}

const DISTINCT_BITS_WORDS: usize = 1125; // 5*9*5*32*10 = 72,000 codes / 64

#[inline]
fn action_code_index(mv: i64, yaw: i64, pitch: i64, buttons: i64, hotbar: i64) -> usize {
    ((((mv as usize) * 9 + yaw as usize) * 5 + pitch as usize) * 32 + buttons as usize) * 10
        + hotbar as usize
}

fn merge_dist(dst: &mut ActionDist, src: &ActionDist) {
    for i in 0..5 {
        dst.mv[i] += src.mv[i];
        dst.pitch[i] += src.pitch[i];
        dst.buttons[i] += src.buttons[i];
    }
    for i in 0..9 {
        dst.yaw[i] += src.yaw[i];
    }
    for i in 0..10 {
        dst.slot[i] += src.slot[i];
    }
}

struct ShardOutcome {
    name: String,
    errors: Vec<String>,
    error_total: u64,
    rows: u64,
    max_tick: u64,
    views: u64,
    cubes: u64,
    view_state_ok: u64,
    moving_rows: u64,
    looking_rows: u64,
    jump_rows: u64,
    dig_rows: u64,
    place_rows: u64,
    slot_rows: u64,
    inventory_stacks: u64,
    tick_gaps: u64,
    gap_ticks: u64,
    palette_mask: u32,
    entity_types: Vec<String>,
    item_types: Vec<String>,
    dist: ActionDist,
    distinct_bits: Vec<u64>,
    previews: Vec<PreviewFrame>,
    quality: QualityAcc,
    // First parsed row boundary markers (indexed by total error count before
    // the tick check and before the slot check, so boundary errors can be
    // spliced into the exact sequential position during the ordered merge).
    first_line_no: u64,
    first_tick: Option<u64>,
    first_hotbar9: usize,
    first_tick_pos: u64,
    first_slot_pos: u64,
    last_tick: Option<u64>,
    last_prev_slot: Option<(u64, u8, usize)>,
    leak: Option<LeakPart>,
}

fn process_shard(path: &Path, preview_limit: usize, leak_enabled: bool) -> ShardOutcome {
    let shard_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "shard".into());
    let file_label = format!("take/{shard_name}");
    let mut errors = Errors::new();

    let mut rows = 0u64;
    let mut max_tick = 0u64;
    let mut views = 0u64;
    let mut cubes = 0u64;
    let mut view_state_ok = 0u64;
    let mut moving_rows = 0u64;
    let mut looking_rows = 0u64;
    let mut jump_rows = 0u64;
    let mut dig_rows = 0u64;
    let mut place_rows = 0u64;
    let mut slot_rows = 0u64;
    let mut inventory_stacks = 0u64;
    let mut tick_gaps = 0u64;
    let mut gap_ticks = 0u64;
    let mut palette_mask = 0u32;
    let mut entities = TypeTracker::default();
    let mut item_types = TypeTracker::default();
    let mut dist = ActionDist::default();
    let mut distinct_bits = vec![0u64; DISTINCT_BITS_WORDS];
    let mut previews: Vec<PreviewFrame> = Vec::new();
    let mut quality = QualityAcc::default();
    let mut prev_tick: Option<u64> = None;
    let mut prev_slot: Option<(u64, u8, usize)> = None;
    let mut buf: Vec<u8> = Vec::new();

    let mut first_seen = false;
    let mut first_line_no = 0u64;
    let mut first_tick: Option<u64> = None;
    let mut first_hotbar9 = 0usize;
    let mut first_tick_pos = 0u64;
    let mut first_slot_pos = 0u64;

    let mut leak_col = if leak_enabled {
        Some(Collector::new())
    } else {
        None
    };
    let mut leak_path_buf = String::new();

    let opened = File::open(path);
    let leak_scanned = opened.is_ok();
    match opened {
        Err(e) => {
            errors.push(format!("{file_label}: unreadable ({})", e.kind()));
        }
        Ok(file) => {
            let mut reader = BufReader::with_capacity(256 * 1024, file);
            let mut line_no = 0u64;
            loop {
                let read = match crate::util::read_line_capped(&mut reader, &mut buf, MAX_LINE_BYTES)
                {
                    Ok(r) => r,
                    Err(e) => {
                        errors.push(format!(
                            "{file_label}: read error after line {line_no}: {}",
                            e.kind()
                        ));
                        break;
                    }
                };
                match read {
                    crate::util::CappedLine::Eof => break,
                    crate::util::CappedLine::TooLong => {
                        line_no += 1;
                        errors.push(format!(
                            "{file_label}:{line_no}: line exceeds the {MAX_LINE_BYTES} byte cap"
                        ));
                        continue;
                    }
                    crate::util::CappedLine::Line => {}
                }
                line_no += 1;
                let text = match std::str::from_utf8(&buf) {
                    Ok(t) => t,
                    Err(_) => {
                        if let Some(col) = leak_col.as_mut() {
                            col.add(
                                Severity::Warning,
                                "non_utf8_row",
                                &file_label,
                                Some(line_no),
                                "line is not valid UTF-8",
                            );
                        }
                        errors.push(format!("{file_label}:{line_no}: line is not valid UTF-8"));
                        continue;
                    }
                };
                let line = text.trim();
                if line.is_empty() {
                    continue;
                }
                let parsed = serde_json::from_str::<Value>(line);
                if let Some(col) = leak_col.as_mut() {
                    let row_opt = parsed.as_ref().ok().filter(|v| v.is_object());
                    leaks::scan_row_parsed(
                        col,
                        &file_label,
                        line_no,
                        line,
                        row_opt,
                        &mut leak_path_buf,
                    );
                }
                let value: Value = match parsed {
                    Ok(v) => v,
                    Err(e) => {
                        errors.push(format!("{file_label}:{line_no}: parse: {e}"));
                        continue;
                    }
                };
                let Some(obj) = value.as_object() else {
                    errors.push(format!(
                        "{file_label}:{line_no}: parse: row is not a JSON object"
                    ));
                    continue;
                };
                rows += 1;

                let tick = obj.get("tick").and_then(Value::as_u64).unwrap_or(0);
                let hotbar9 = obj.get("hotbar9").and_then(Value::as_u64).unwrap_or(0) as usize;
                let is_first = !first_seen;
                if is_first {
                    first_seen = true;
                    first_line_no = line_no;
                    first_tick = Some(tick);
                    first_hotbar9 = hotbar9;
                }

                // Authored hint fields must never be recorded (dataset.rs rule).
                if ["task", "goal_dir", "goal_dist"]
                    .iter()
                    .any(|k| obj.get(*k).map(|v| !v.is_null()).unwrap_or(false))
                {
                    errors.push(format!(
                        "{file_label}:{line_no}: authored hint field (task/goal_dir/goal_dist) must not be recorded"
                    ));
                }

                // Schema-2 contract (stricter than dataset.rs, which ignores v).
                let row_v = obj.get("v").and_then(Value::as_u64);
                if row_v != Some(2) {
                    errors.push(format!(
                        "{file_label}:{line_no}: row schema v {row_v:?} (want 2)"
                    ));
                }

                // Tick order (global across shards, merged in shard order).
                // The cross-shard check runs after the row's local `tick 0`
                // check, so record its splice position here.
                if tick == 0 {
                    errors.push(format!("{file_label}:{line_no}: tick 0 or missing"));
                }
                if is_first {
                    first_tick_pos = errors.total();
                }
                if let Some(prev) = prev_tick {
                    if tick == prev {
                        errors.push(format!("{file_label}:{line_no}: duplicate tick {tick}"));
                    } else if tick < prev {
                        errors.push(format!(
                            "{file_label}:{line_no}: tick went backwards {prev} -> {tick}"
                        ));
                    } else if tick > prev + 1 {
                        tick_gaps += 1;
                        gap_ticks += tick - prev - 1;
                    }
                }
                prev_tick = Some(tick);
                max_tick = max_tick.max(tick);

                // Basic player state fields must be present and finite.
                let pos_xyz: Option<[f64; 3]> = obj
                    .get("pos")
                    .and_then(Value::as_object)
                    .and_then(|p| {
                        let x = finite(p.get("x"))?;
                        let y = finite(p.get("y"))?;
                        let z = finite(p.get("z"))?;
                        Some([x, y, z])
                    });
                if pos_xyz.is_none() {
                    errors.push(format!(
                        "{file_label}:{line_no}: pos missing or non-finite"
                    ));
                }
                let hp_val = finite(obj.get("hp"));
                if hp_val.is_none() {
                    errors.push(format!(
                        "{file_label}:{line_no}: hp missing or non-finite"
                    ));
                }

                // Controls / look deltas.
                let controls = match obj.get("controls") {
                    None | Some(Value::Null) => None,
                    Some(Value::Object(m)) => Some(m),
                    Some(_) => {
                        errors.push(format!(
                            "{file_label}:{line_no}: controls is not an object"
                        ));
                        None
                    }
                };
                let dyaw = match obj.get("dyaw") {
                    None | Some(Value::Null) => 0.0,
                    Some(v) => match finite(Some(v)) {
                        Some(f) => f,
                        None => {
                            errors.push(format!(
                                "{file_label}:{line_no}: dyaw is not a finite number"
                            ));
                            0.0
                        }
                    },
                };
                let dpitch = match obj.get("dpitch") {
                    None | Some(Value::Null) => 0.0,
                    Some(v) => match finite(Some(v)) {
                        Some(f) => f,
                        None => {
                            errors.push(format!(
                                "{file_label}:{line_no}: dpitch is not a finite number"
                            ));
                            0.0
                        }
                    },
                };
                let c_up = controls_bool(controls, "up");
                let c_down = controls_bool(controls, "down");
                let c_left = controls_bool(controls, "left");
                let c_right = controls_bool(controls, "right");
                let c_jump = controls_bool(controls, "jump");
                let c_sneak = controls_bool(controls, "sneak");
                let c_aux1 =
                    controls_bool(controls, "aux1") || controls_bool(controls, "sprint");
                let c_dig = controls_bool(controls, "dig");
                let c_place = controls_bool(controls, "place");
                if c_up || c_down || c_left || c_right {
                    moving_rows += 1;
                }
                if dyaw.abs() > 1e-9 || dpitch.abs() > 1e-9 {
                    looking_rows += 1;
                }
                if c_jump {
                    jump_rows += 1;
                }
                if c_dig {
                    dig_rows += 1;
                }
                if c_place {
                    place_rows += 1;
                }

                // Action: presence, integer types, ranges, agreement with controls.
                let mut action_hotbar: Option<u8> = None;
                let mut action_code: Option<u32> = None;
                let mut yaw_sign: Option<i8> = None;
                match obj.get("action").and_then(Value::as_object) {
                    None => {
                        errors.push(format!("{file_label}:{line_no}: missing action"));
                    }
                    Some(act) => {
                        let keys = ["mv", "yaw", "pitch", "hotbar", "buttons"];
                        let mut vals = [0i64; 5];
                        let mut ok = true;
                        for (i, key) in keys.iter().enumerate() {
                            match act.get(*key).and_then(Value::as_i64) {
                                Some(v) => vals[i] = v,
                                None => {
                                    ok = false;
                                    errors.push(format!(
                                        "{file_label}:{line_no}: action field {key} missing or not an integer"
                                    ));
                                }
                            }
                        }
                        if ok {
                            // keys order: mv, yaw, pitch, hotbar, buttons
                            let (mv, yaw, pitch, hotbar_v, buttons) =
                                (vals[0], vals[1], vals[2], vals[3], vals[4]);
                            let in_range = (0..=4).contains(&mv)
                                && (0..=8).contains(&yaw)
                                && (0..=4).contains(&pitch)
                                && (0..=31).contains(&buttons)
                                && (0..=9).contains(&hotbar_v);
                            if !in_range {
                                errors.push(format!(
                                    "{file_label}:{line_no}: action out of range mv={mv} yaw={yaw} pitch={pitch} buttons={buttons} hotbar={hotbar_v}"
                                ));
                            } else {
                                let (dmv, dyaw_a, dpitch_a, dbuttons) =
                                    derive_action(controls, dyaw, dpitch);
                                if mv != dmv as i64
                                    || yaw != dyaw_a as i64
                                    || pitch != dpitch_a as i64
                                    || buttons != dbuttons as i64
                                {
                                    errors.push(format!(
                                        "{file_label}:{line_no}: action (mv={mv}, yaw={yaw}, pitch={pitch}, buttons={buttons}) does not match controls/dyaw/dpitch (derived mv={dmv}, yaw={dyaw_a}, pitch={dpitch_a}, buttons={dbuttons})"
                                    ));
                                }
                                action_hotbar = Some(hotbar_v as u8);
                                let code = action_code_index(mv, yaw, pitch, buttons, hotbar_v);
                                action_code = Some(code as u32);
                                distinct_bits[code >> 6] |= 1u64 << (code & 63);
                                let ys = yaw - 4;
                                yaw_sign = if ys > 0 {
                                    Some(1)
                                } else if ys < 0 {
                                    Some(-1)
                                } else {
                                    None
                                };
                                if hotbar_v != 0 {
                                    slot_rows += 1;
                                }
                                dist.mv[mv as usize] += 1;
                                dist.yaw[yaw as usize] += 1;
                                dist.pitch[pitch as usize] += 1;
                                if buttons & 1 != 0 {
                                    dist.buttons[0] += 1;
                                }
                                if buttons & 2 != 0 {
                                    dist.buttons[1] += 1;
                                }
                                if buttons & 4 != 0 {
                                    dist.buttons[2] += 1;
                                }
                                if buttons & 8 != 0 {
                                    dist.buttons[3] += 1;
                                }
                                if buttons & 16 != 0 {
                                    dist.buttons[4] += 1;
                                }
                                dist.slot[hotbar_v as usize] += 1;
                            }
                        }
                    }
                }
                // Inventory sanity (dataset.rs check_inventory).
                if let Some(inv) = obj.get("inventory_v2").filter(|v| !v.is_null()) {
                    inventory_stacks +=
                        check_inventory(inv, &file_label, line_no, &mut errors, &mut item_types);
                }

                // Eye view (48x27 rle2_v1): allocation-free validation for every
                // frame, full decode only for the first preview frames.
                let mut row_view_tick: Option<u64> = None;
                match obj.get("view").filter(|v| !v.is_null()) {
                    Some(view_val) => {
                        views += 1;
                        let server_time = finite(obj.get("server_time")).unwrap_or(0.0);
                        let xp_present = obj.get("xp").map(|v| !v.is_null()).unwrap_or(false);
                        if server_time > 0.0 && xp_present {
                            view_state_ok += 1;
                        }
                        row_view_tick = obj.get("view_tick").and_then(Value::as_u64);
                        match validate_view_rle_fast(view_val) {
                            Ok(meta) => {
                                palette_mask |= meta.palette_mask;
                                if let Some(arr) = meta.entities_arr {
                                    for e in arr {
                                        if let Some(name) = e
                                            .as_object()
                                            .and_then(|o| o.get("name"))
                                            .and_then(Value::as_str)
                                        {
                                            entities.track(name);
                                        }
                                    }
                                }
                                if row_view_tick != Some(meta.tick) {
                                    errors.push(format!(
                                        "{file_label}:{line_no}: view_tick {row_view_tick:?} != view.tick {}",
                                        meta.tick
                                    ));
                                }
                                if previews.len() < preview_limit {
                                    match decode_view_rle(view_val) {
                                        Ok(decoded) => previews.push(PreviewFrame::from_decoded(
                                            decoded,
                                            tick,
                                            row_view_tick,
                                        )),
                                        Err(e) => errors.push(format!(
                                            "{file_label}:{line_no}: view: {e}"
                                        )),
                                    }
                                }
                            }
                            Err(e) => {
                                errors.push(format!("{file_label}:{line_no}: view: {e}"))
                            }
                        }
                    }
                    None => {
                        let has_view_tick = obj
                            .get("view_tick")
                            .map(|v| !v.is_null())
                            .unwrap_or(false);
                        if has_view_tick {
                            errors.push(format!(
                                "{file_label}:{line_no}: view_tick without view"
                            ));
                        }
                    }
                }
                let _ = row_view_tick;

                // Cube sample (vox16).
                match obj.get("vox16").filter(|v| !v.is_null()) {
                    Some(vox_val) => {
                        cubes += 1;
                        let (vox_tick, result) = validate_vox16(vox_val);
                        if let Err(e) = result {
                            errors.push(format!("{file_label}:{line_no}: vox16: {e}"));
                        }
                        if let Some(t) = obj.get("vox16_tick").and_then(Value::as_u64) {
                            if vox_tick != 0 && vox_tick != t {
                                errors.push(format!(
                                    "{file_label}:{line_no}: vox16_tick {t} != vox16.tick {vox_tick}"
                                ));
                            }
                        }
                    }
                    None => {
                        let has_vox_tick = obj
                            .get("vox16_tick")
                            .map(|v| !v.is_null())
                            .unwrap_or(false);
                        if has_vox_tick {
                            errors.push(format!(
                                "{file_label}:{line_no}: vox16_tick without vox16"
                            ));
                        }
                    }
                }

                // Additive gameplay-quality signals (never affect passed/eligibility).
                let dead = obj
                    .get("br_flags")
                    .and_then(|f| f.get("dead"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || hp_val.map(|h| h <= 0.0).unwrap_or(false);
                let idle = !(c_up
                    || c_down
                    || c_left
                    || c_right
                    || c_jump
                    || c_sneak
                    || c_aux1
                    || c_dig
                    || c_place)
                    && dyaw.abs() <= 1e-9
                    && dpitch.abs() <= 1e-9
                    && action_hotbar.map_or(true, |h| h == 0);
                quality.observe(
                    dead,
                    idle,
                    action_code,
                    yaw_sign,
                    pos_xyz,
                    obj.get("br_dimension").and_then(Value::as_str),
                );

                // Slot label must match the next row's observed hotbar slot.
                if is_first {
                    first_slot_pos = errors.total();
                }
                if let Some((prev_row_tick, prev_action_hotbar, prev_hotbar9)) = prev_slot {
                    let expected = if prev_action_hotbar != 0 {
                        prev_action_hotbar as usize
                    } else {
                        prev_hotbar9
                    };
                    if hotbar9 != expected {
                        errors.push(format!(
                            "{file_label}:{line_no}: slot alignment at tick {prev_row_tick}: next hotbar9 {hotbar9} != expected {expected}"
                        ));
                    }
                }
                if let Some(hb) = action_hotbar {
                    prev_slot = Some((tick, hb, hotbar9));
                } else {
                    prev_slot = None;
                }
            }
        }
    }

    let error_total = errors.total();
    let leak = leak_col.map(|c| c.into_part(leak_scanned));
    ShardOutcome {
        name: shard_name,
        errors: errors.list,
        error_total,
        rows,
        max_tick,
        views,
        cubes,
        view_state_ok,
        moving_rows,
        looking_rows,
        jump_rows,
        dig_rows,
        place_rows,
        slot_rows,
        inventory_stacks,
        tick_gaps,
        gap_ticks,
        palette_mask,
        entity_types: entities.order,
        item_types: item_types.order,
        dist,
        distinct_bits,
        previews,
        quality,
        first_line_no,
        first_tick,
        first_hotbar9,
        first_tick_pos,
        first_slot_pos,
        last_tick: prev_tick,
        last_prev_slot: prev_slot,
        leak,
    }
}

/// Insert cross-shard boundary errors into a shard's stored error prefix at
/// the exact sequential positions (before the tick check and slot check of the
/// shard's first parsed row), keeping the first `MAX_STORED_ERRORS`.
fn splice_boundary_errors(
    local: Vec<String>,
    local_total: u64,
    tick_pos: u64,
    tick_err: Option<String>,
    slot_pos: u64,
    slot_err: Option<String>,
) -> (Vec<String>, u64) {
    let extra = u64::from(tick_err.is_some()) + u64::from(slot_err.is_some());
    let total = local_total + extra;
    if tick_err.is_none() && slot_err.is_none() {
        return (local, total);
    }
    let mut out = Vec::with_capacity((local.len() + 2).min(MAX_STORED_ERRORS));
    let len = local.len();
    for i in 0..=len {
        if i as u64 == tick_pos {
            if let Some(e) = &tick_err {
                if out.len() < MAX_STORED_ERRORS {
                    out.push(e.clone());
                }
            }
        }
        if i as u64 == slot_pos {
            if let Some(e) = &slot_err {
                if out.len() < MAX_STORED_ERRORS {
                    out.push(e.clone());
                }
            }
        }
        if i < len && out.len() < MAX_STORED_ERRORS {
            out.push(local[i].clone());
        }
    }
    (out, total)
}

fn validate_impl(
    work_dir: &Path,
    manifest: Option<&Value>,
    preview_limit: usize,
    leak_enabled: bool,
) -> (ValidationOutput, Option<LeakReport>) {
    let mut errors = Errors::new();
    let mut warnings: Vec<String> = Vec::new();
    let meta = parse_meta(work_dir, &mut errors);
    let take_dir = work_dir.join("take");
    let shards = list_shards(&take_dir, &mut errors);

    if shards.len() != meta.shards && meta.write_errors == 0 {
        warnings.push(format!(
            "meta says {} shards, directory holds {}",
            meta.shards,
            shards.len()
        ));
    }

    let mut total_bytes = 0u64;
    for (_, path) in &shards {
        total_bytes += fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }

    // Run shard validation (and fused leak scanning) in parallel. Each worker
    // returns an order-preserving partial result; the merge below replays the
    // cross-shard tick/slot boundary rules in numeric shard order.
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(shards.len().max(1))
        .max(1);
    let mut ordered: Vec<(usize, ShardOutcome)> = Vec::with_capacity(shards.len());
    if shards.len() <= 1 {
        if let Some((_, path)) = shards.first() {
            ordered.push((0, process_shard(path, preview_limit, leak_enabled)));
        }
    } else {
        let next = AtomicUsize::new(0);
        let (tx, rx) = mpsc::channel::<(usize, ShardOutcome)>();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let tx = tx.clone();
                let next = &next;
                let shards = &shards;
                scope.spawn(move || loop {
                    let idx = next.fetch_add(1, Ordering::Relaxed);
                    if idx >= shards.len() {
                        break;
                    }
                    let out = process_shard(&shards[idx].1, preview_limit, leak_enabled);
                    if tx.send((idx, out)).is_err() {
                        break;
                    }
                });
            }
            drop(tx);
            for _ in 0..shards.len() {
                match rx.recv() {
                    Ok(item) => ordered.push(item),
                    Err(_) => break,
                }
            }
        });
    }
    ordered.sort_by_key(|(idx, _)| *idx);

    // Merge partial results in shard order, replaying cross-shard error/gap
    // checks at each shard's first parsed row.
    let total_errors_before = errors.total();
    let mut stored_errors: Vec<String> = errors.list.clone();
    let mut total_errors = total_errors_before;

    let mut rows = 0u64;
    let mut ticks = 0u64;
    let mut views = 0u64;
    let mut cubes = 0u64;
    let mut view_state_ok = 0u64;
    let mut moving_rows = 0u64;
    let mut looking_rows = 0u64;
    let mut jump_rows = 0u64;
    let mut dig_rows = 0u64;
    let mut place_rows = 0u64;
    let mut slot_rows = 0u64;
    let mut inventory_stacks = 0u64;
    let mut tick_gaps = 0u64;
    let mut gap_ticks = 0u64;
    let mut palette_mask = 0u32;
    let mut entity_types = TypeTracker::default();
    let mut item_types = TypeTracker::default();
    let mut dist = ActionDist::default();
    let mut distinct_bits = vec![0u64; DISTINCT_BITS_WORDS];
    let mut previews: Vec<PreviewFrame> = Vec::new();
    let mut quality = QualityAcc::default();
    let mut prev_tick: Option<u64> = None;
    let mut prev_slot: Option<(u64, u8, usize)> = None;
    let (mut leak_base, mut leak_scanned) = if leak_enabled {
        let (col, n) = leaks::scan_manifest_and_meta(work_dir);
        (Some(col), n)
    } else {
        (None, 0usize)
    };

    for (_idx, out) in ordered {
        let mut tick_err: Option<String> = None;
        if let (Some(prev), Some(cur)) = (prev_tick, out.first_tick) {
            if cur == prev {
                tick_err = Some(format!(
                    "take/{}:{}: duplicate tick {cur}",
                    out.name, out.first_line_no
                ));
            } else if cur < prev {
                tick_err = Some(format!(
                    "take/{}:{}: tick went backwards {prev} -> {cur}",
                    out.name, out.first_line_no
                ));
            } else if cur > prev + 1 {
                tick_gaps += 1;
                gap_ticks += cur - prev - 1;
            }
        }
        let mut slot_err: Option<String> = None;
        if out.first_tick.is_some() {
            if let Some((prev_row_tick, prev_action_hotbar, prev_hotbar9)) = prev_slot {
                let expected = if prev_action_hotbar != 0 {
                    prev_action_hotbar as usize
                } else {
                    prev_hotbar9
                };
                if out.first_hotbar9 != expected {
                    slot_err = Some(format!(
                        "take/{}:{}: slot alignment at tick {prev_row_tick}: next hotbar9 {} != expected {expected}",
                        out.name, out.first_line_no, out.first_hotbar9
                    ));
                }
            }
        }
        // Only splice boundary errors for shards that actually have a first row.
        let (tick_pos, slot_pos, tick_err, slot_err) = if out.first_tick.is_some() {
            (
                out.first_tick_pos,
                out.first_slot_pos,
                tick_err,
                slot_err,
            )
        } else {
            (0, 0, None, None)
        };
        let (shard_errors, shard_error_total) = splice_boundary_errors(
            out.errors,
            out.error_total,
            tick_pos,
            tick_err,
            slot_pos,
            slot_err,
        );
        total_errors += shard_error_total;
        if stored_errors.len() < MAX_STORED_ERRORS {
            let room = MAX_STORED_ERRORS - stored_errors.len();
            stored_errors.extend(shard_errors.into_iter().take(room));
        }

        rows += out.rows;
        ticks = ticks.max(out.max_tick);
        views += out.views;
        cubes += out.cubes;
        view_state_ok += out.view_state_ok;
        moving_rows += out.moving_rows;
        looking_rows += out.looking_rows;
        jump_rows += out.jump_rows;
        dig_rows += out.dig_rows;
        place_rows += out.place_rows;
        slot_rows += out.slot_rows;
        inventory_stacks += out.inventory_stacks;
        tick_gaps += out.tick_gaps;
        gap_ticks += out.gap_ticks;
        palette_mask |= out.palette_mask;
        entity_types.merge(&out.entity_types);
        item_types.merge(&out.item_types);
        merge_dist(&mut dist, &out.dist);
        for (a, b) in distinct_bits.iter_mut().zip(out.distinct_bits.iter()) {
            *a |= *b;
        }
        if previews.len() < preview_limit && !out.previews.is_empty() {
            let room = preview_limit - previews.len();
            previews.extend(out.previews.into_iter().take(room));
        }
        quality.merge(&out.quality);
        if out.rows > 0 {
            prev_tick = out.last_tick;
            prev_slot = out.last_prev_slot;
        }
        if let Some(col) = leak_base.as_mut() {
            if let Some(part) = out.leak {
                if part.scanned {
                    leak_scanned += 1;
                }
                col.merge_part(part);
            }
        }
    }
    errors.list = stored_errors;
    errors.dropped = total_errors.saturating_sub(errors.list.len() as u64);

    // ---- finalize derived statistics (same formulas as dataset.rs) ----
    let duration_s = ticks as f64 / meta.tick_hz;
    let view_pct = if rows > 0 {
        100.0 * views as f64 / rows as f64
    } else {
        0.0
    };
    let cube_pct = if rows > 0 {
        100.0 * cubes as f64 / rows as f64
    } else {
        0.0
    };
    let view_state_pct = if views > 0 {
        100.0 * view_state_ok as f64 / views as f64
    } else {
        0.0
    };
    let bytes_per_row = if rows > 0 {
        total_bytes as f64 / rows as f64
    } else {
        0.0
    };
    let projected_10h_bytes = bytes_per_row * meta.tick_hz * 3600.0 * 10.0;

    // ---- warnings & errors in dataset.rs order ----
    if views == 0 {
        warnings.push("no view frames in this take".into());
    }
    if views > 0 && view_state_ok < views {
        warnings.push(format!(
            "{} of {} view frames lack bridge server_time/xp; the time_of_day and xp state tokens would be zero there",
            views - view_state_ok,
            views
        ));
    }
    if cubes == 0 {
        warnings.push("no vox16 frames in this take".into());
    }
    if rows != meta.ticks && meta.write_errors == 0 {
        warnings.push(format!("meta says {} ticks, rows read {}", meta.ticks, rows));
    }
    if gap_ticks > 0 {
        if gap_ticks == meta.dropped {
            warnings.push(format!("{} ticks dropped (meta explains)", gap_ticks));
        } else {
            errors.push(format!(
                "{gap_ticks} missing ticks, meta says {} dropped",
                meta.dropped
            ));
        }
    }
    if meta.state_errors > 0 {
        warnings.push(format!(
            "{} ticks had no readable bridge state",
            meta.state_errors
        ));
    }
    if meta.write_errors > 0 {
        warnings.push(format!("{} write errors", meta.write_errors));
    }
    if rows == 0 {
        errors.push("take has no rows".into());
    }
    if ticks == 0 {
        errors.push("take has no ticks".into());
    }

    let distinct_codes = distinct_bits
        .iter()
        .map(|w| w.count_ones() as usize)
        .sum::<usize>();
    dist.distinct_codes = distinct_codes;
    let quality_signals = quality.finish(rows, dist.total(), distinct_codes);

    // ---- compare with report.json and manifest summaries ----
    let base_passed = errors.total() == 0 && rows > 0 && ticks > 0;
    let mut consistency = ConsistencyReport::default();

    // Working copy of the computed numbers used by both comparisons.
    let computed_errors = errors.total();
    let computed_warnings = warnings.len() as u64;

    // 1) validation/report.json
    let report_path = work_dir.join("validation").join("report.json");
    match read_capped_to_string(&report_path, MAX_REPORT_BYTES) {
        Err(_) => {
            consistency.disagreements.push(Disagreement {
                source: "validation/report.json".into(),
                field: "<file>".into(),
                reported: "missing, unreadable or oversized".into(),
                computed: "required report.json".into(),
            });
        }
        Ok(text) => match serde_json::from_str::<Value>(strip_bom(&text)) {
            Err(e) => {
                consistency.disagreements.push(Disagreement {
                    source: "validation/report.json".into(),
                    field: "<json>".into(),
                    reported: format!("parse error: {e}"),
                    computed: "valid JSON object".into(),
                });
            }
            Ok(Value::Object(rv)) => {
                consistency.checked_report_json = true;
                let src = "validation/report.json";
                cmp_bool(&mut consistency, src, &rv, "passed", base_passed);
                cmp_str(&mut consistency, src, &rv, "quality", &meta.quality);
                cmp_u64(&mut consistency, src, &rv, "rows", rows);
                cmp_u64(&mut consistency, src, &rv, "ticks", ticks);
                cmp_f64(&mut consistency, src, &rv, "duration_s", duration_s);
                cmp_f64(&mut consistency, src, &rv, "view_pct", view_pct);
                cmp_f64(&mut consistency, src, &rv, "cube_pct", cube_pct);
                cmp_f64(&mut consistency, src, &rv, "view_state_pct", view_state_pct);
                cmp_u64(&mut consistency, src, &rv, "dropped", meta.dropped);
                cmp_u64(&mut consistency, src, &rv, "state_errors", meta.state_errors);
                cmp_u64(&mut consistency, src, &rv, "write_errors", meta.write_errors);
                cmp_u64(&mut consistency, src, &rv, "errors", computed_errors);
                cmp_u64(&mut consistency, src, &rv, "warnings", computed_warnings);
                cmp_u64(&mut consistency, src, &rv, "bytes", total_bytes);
            }
            Ok(_) => {
                consistency.disagreements.push(Disagreement {
                    source: "validation/report.json".into(),
                    field: "<json>".into(),
                    reported: "not a JSON object".into(),
                    computed: "JSON object".into(),
                });
            }
        },
    }

    // 2) manifest.validation and manifest.take
    if let Some(mv) = manifest {
        let src = "manifest.json validation";
        match mv.get("validation").and_then(Value::as_object) {
            Some(val) => {
                consistency.checked_manifest_validation = true;
                cmp_bool(&mut consistency, src, val, "passed", base_passed);
                cmp_u64(&mut consistency, src, val, "errors", computed_errors);
                cmp_u64(&mut consistency, src, val, "warnings", computed_warnings);
                cmp_f64(&mut consistency, src, val, "duration_s", duration_s);
                cmp_f64(&mut consistency, src, val, "view_pct", view_pct);
                cmp_f64(&mut consistency, src, val, "cube_pct", cube_pct);
                cmp_f64(&mut consistency, src, val, "view_state_pct", view_state_pct);
                cmp_u64(&mut consistency, src, val, "dropped", meta.dropped);
                cmp_u64(&mut consistency, src, val, "state_errors", meta.state_errors);
                cmp_u64(&mut consistency, src, val, "write_errors", meta.write_errors);
                cmp_u64(&mut consistency, src, val, "bytes", total_bytes);
            }
            None => consistency.disagreements.push(Disagreement {
                source: src.into(),
                field: "validation".into(),
                reported: "missing or not an object".into(),
                computed: "present".into(),
            }),
        }
        let src = "manifest.json take";
        match mv.get("take").and_then(Value::as_object) {
            Some(take) => {
                consistency.checked_manifest_take = true;
                cmp_opt_str(
                    &mut consistency,
                    src,
                    take,
                    "take_uid",
                    meta.take_uid.as_deref(),
                );
                cmp_str(&mut consistency, src, take, "quality", &meta.quality);
                cmp_f64(&mut consistency, src, take, "duration_s", duration_s);
                cmp_u64(&mut consistency, src, take, "rows", rows);
                cmp_u64(&mut consistency, src, take, "ticks", ticks);
                let rec = take.get("recovered").and_then(Value::as_bool);
                if rec != Some(meta.recovered) {
                    consistency.disagreements.push(Disagreement {
                        source: src.into(),
                        field: "recovered".into(),
                        reported: fmt_opt(rec),
                        computed: meta.recovered.to_string(),
                    });
                }
                let wid = take.get("world_id_included").and_then(Value::as_bool);
                if wid != Some(false) {
                    consistency.disagreements.push(Disagreement {
                        source: src.into(),
                        field: "world_id_included".into(),
                        reported: fmt_opt(wid),
                        computed: "false".into(),
                    });
                }
            }
            None => consistency.disagreements.push(Disagreement {
                source: src.into(),
                field: "take".into(),
                reported: "missing or not an object".into(),
                computed: "present".into(),
            }),
        }
    }

    let passed = base_passed && consistency.disagreements.is_empty();

    let palette_ids: Vec<u32> = (0..25u32)
        .filter(|i| palette_mask & (1u32 << i) != 0)
        .collect();
    let report = ValidationReport {
        passed,
        quality: meta.quality.clone(),
        rows,
        ticks,
        duration_s,
        shards: shards.len(),
        dropped: meta.dropped,
        state_errors: meta.state_errors,
        write_errors: meta.write_errors,
        views,
        cubes,
        view_state_ok,
        view_pct,
        cube_pct,
        view_state_pct,
        moving_rows,
        looking_rows,
        jump_rows,
        dig_rows,
        place_rows,
        slot_rows,
        palette_ids,
        entity_types: entity_types.set.into_iter().collect(),
        item_types: item_types.set.into_iter().collect(),
        inventory_stacks,
        bytes: total_bytes,
        bytes_per_row,
        projected_10h_bytes,
        tick_gaps,
        gap_ticks,
        errors: errors.list,
        errors_dropped: errors.dropped,
        warnings,
        action_dist: dist,
        quality_signals,
        tick_hz: meta.tick_hz,
        meta_take_uid: meta.take_uid,
        meta_finalized: meta.finalized,
        consistency,
        validator_scope: VALIDATOR_SCOPE.to_string(),
    }
    .into_output(previews);
    let leak_report = leak_base.map(|col| col.finish(leak_scanned));
    (report, leak_report)
}

/// Validate one extracted/read-only bundle work directory.
pub fn validate_take(
    work_dir: &Path,
    manifest: Option<&Value>,
    preview_limit: usize,
) -> ValidationOutput {
    validate_impl(work_dir, manifest, preview_limit, false).0
}

/// Validate and leak-scan a work directory in one read/parse pass, returning
/// the exact same reports as `validate_take` + `leaks::scan_leaks`.
pub fn validate_take_with_leaks(
    work_dir: &Path,
    manifest: Option<&Value>,
    preview_limit: usize,
) -> (ValidationOutput, LeakReport) {
    let (out, leaks) = validate_impl(work_dir, manifest, preview_limit, true);
    (out, leaks.expect("leak scan requested"))
}

impl ValidationReport {
    fn into_output(self, preview: Vec<PreviewFrame>) -> ValidationOutput {
        ValidationOutput {
            report: self,
            preview,
        }
    }
}

fn fmt_opt<T: std::fmt::Display>(v: Option<T>) -> String {
    match v {
        Some(x) => x.to_string(),
        None => "<missing>".into(),
    }
}

fn value_str(v: Option<&Value>) -> String {
    match v {
        None => "<missing>".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn push_dis(consistency: &mut ConsistencyReport, source: &str, field: &str, reported: String, computed: String) {
    consistency.disagreements.push(Disagreement {
        source: source.into(),
        field: field.into(),
        reported,
        computed,
    });
}

fn cmp_bool(
    consistency: &mut ConsistencyReport,
    source: &str,
    obj: &serde_json::Map<String, Value>,
    field: &str,
    computed: bool,
) {
    let reported = obj.get(field).and_then(Value::as_bool);
    if reported != Some(computed) {
        push_dis(
            consistency,
            source,
            field,
            match obj.get(field) {
                None => "<missing>".into(),
                Some(v) => v.to_string(),
            },
            computed.to_string(),
        );
    }
}

fn cmp_u64(
    consistency: &mut ConsistencyReport,
    source: &str,
    obj: &serde_json::Map<String, Value>,
    field: &str,
    computed: u64,
) {
    let reported = obj.get(field).and_then(Value::as_u64);
    if reported != Some(computed) {
        push_dis(
            consistency,
            source,
            field,
            value_str(obj.get(field)),
            computed.to_string(),
        );
    }
}

fn cmp_str(
    consistency: &mut ConsistencyReport,
    source: &str,
    obj: &serde_json::Map<String, Value>,
    field: &str,
    computed: &str,
) {
    let reported = obj.get(field).and_then(Value::as_str);
    if reported != Some(computed) {
        push_dis(
            consistency,
            source,
            field,
            value_str(obj.get(field)),
            format!("{computed:?}"),
        );
    }
}

fn cmp_opt_str(
    consistency: &mut ConsistencyReport,
    source: &str,
    obj: &serde_json::Map<String, Value>,
    field: &str,
    computed: Option<&str>,
) {
    let reported = obj.get(field).and_then(Value::as_str);
    if reported != computed {
        push_dis(
            consistency,
            source,
            field,
            value_str(obj.get(field)),
            fmt_opt(computed),
        );
    }
}

fn cmp_f64(
    consistency: &mut ConsistencyReport,
    source: &str,
    obj: &serde_json::Map<String, Value>,
    field: &str,
    computed: f64,
) {
    let reported = obj.get(field).and_then(Value::as_f64);
    let close = reported
        .map(|r| {
            let scale = r.abs().max(computed.abs()).max(1.0);
            (r - computed).abs() <= 1e-6 * scale
        })
        .unwrap_or(false);
    if !close {
        push_dis(
            consistency,
            source,
            field,
            value_str(obj.get(field)),
            format!("{computed}"),
        );
    }
}

/// Read `manifest.json` from a work dir as JSON (None when absent/invalid).
pub fn read_manifest_value(work_dir: &Path) -> Option<Value> {
    let text = read_capped_to_string(
        &work_dir.join(crate::bundle::MANIFEST_NAME),
        crate::bundle::MAX_MANIFEST_BYTES,
    )
    .ok()?;
    serde_json::from_str::<Value>(strip_bom(&text)).ok()
}

/// Convenience for callers that only need the report.
pub fn validation_report(work_dir: &Path) -> ValidationReport {
    let manifest = read_manifest_value(work_dir);
    validate_take(work_dir, manifest.as_ref(), MAX_PREVIEW_FRAMES).report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{self, FixtureSpec};
    use std::collections::BTreeMap;
    use tempfile::TempDir;

    fn validate_files(files: &BTreeMap<String, Vec<u8>>) -> ValidationOutput {
        let dir = TempDir::new().unwrap();
        fixture::write_folder(files, dir.path()).unwrap();
        let manifest = fixture::manifest_of(files).ok();
        validate_take(dir.path(), manifest.as_ref(), MAX_PREVIEW_FRAMES)
    }

    fn good_files() -> BTreeMap<String, Vec<u8>> {
        fixture::build_files(&FixtureSpec::default()).unwrap()
    }

    fn has_error(o: &ValidationOutput, needle: &str) -> bool {
        o.report
            .errors
            .iter()
            .any(|e| e.to_lowercase().contains(&needle.to_lowercase()))
    }

    #[test]
    fn good_fixture_passes_with_no_errors_or_warnings() {
        let files = good_files();
        let o = validate_files(&files);
        let r = &o.report;
        assert!(r.passed, "errors: {:?}\nwarnings: {:?}", r.errors, r.warnings);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert_eq!(r.rows, 24);
        assert_eq!(r.ticks, 24);
        assert!((r.duration_s - 1.2).abs() < 1e-9);
        assert_eq!(r.shards, 2);
        assert_eq!(r.views, 6);
        assert_eq!(r.cubes, 3);
        assert!((r.view_pct - 25.0).abs() < 1e-9);
        assert!((r.cube_pct - 12.5).abs() < 1e-9);
        assert_eq!(r.quality, "good");
        assert_eq!(r.dropped, 0);
        assert_eq!(r.state_errors, 0);
        assert_eq!(r.write_errors, 0);
        assert!(r.consistency.checked_report_json);
        assert!(r.consistency.checked_manifest_validation);
        assert!(r.consistency.checked_manifest_take);
        assert!(
            r.consistency.disagreements.is_empty(),
            "{:?}",
            r.consistency.disagreements
        );
        assert!(r.view_pct > 0.0);
        assert_eq!(r.slot_rows, 1);
        assert_eq!(r.moving_rows + r.looking_rows > 0, true);
        assert_eq!(r.action_dist.total(), 24);
        assert_eq!(r.action_dist.slot[4], 1); // tick 13 switches to slot 4
        assert_eq!(r.action_dist.slot[0], 23); // keep on all other ticks
        // Equals the raw byte count of the valid rows.
        assert!(r.bytes > 10_000);
        // First 8 of 6 eye frames kept (all of them).
        assert_eq!(o.preview.len(), 6);
        assert_eq!(o.preview[0].tick, 2);
        assert_eq!(o.preview[0].view_tick, Some(2));
        assert_eq!(o.preview[0].entity_cells(), 4);
        assert_eq!(o.preview[0].entities, vec!["mobs:cow".to_string()]);
        assert_eq!(o.preview[1].entities, vec!["player".to_string()]);
        assert_eq!(o.preview[0].info().palette_ids.len(), 25);
    }

    #[test]
    fn preview_is_capped_to_first_eight_eye_frames() {
        let files = fixture::build_files(&FixtureSpec {
            rows: 80,
            ..FixtureSpec::default()
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(o.report.passed, "{:?}", o.report.errors);
        assert_eq!(o.report.views, 20);
        assert_eq!(o.preview.len(), MAX_PREVIEW_FRAMES);
        assert_eq!(o.preview[7].tick, 30);
        let _ = validate_take;
    }

    #[test]
    fn bad_action_ranges_fail_validation() {
        for (field, value) in [
            ("mv", 5u64),
            ("mv", 255),
            ("yaw", 9),
            ("pitch", 5),
            ("buttons", 32),
            ("buttons", 255),
            ("hotbar", 10),
        ] {
            let mut files = good_files();
            fixture::edit_row_at(&mut files, 3, |row| {
                row["action"][field] = serde_json::json!(value);
            })
            .unwrap();
            let o = validate_files(&files);
            assert!(!o.report.passed, "{field}={value} should fail");
            assert!(
                has_error(&o, "action") || has_error(&o, field),
                "{field}={value}: {:?}",
                o.report.errors
            );
        }
        // Missing action field.
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 4, |row| {
            row["action"].as_object_mut().unwrap().remove("hotbar");
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(has_error(&o, "hotbar"), "{:?}", o.report.errors);
    }

    #[test]
    fn action_must_agree_with_controls_and_derived_slot() {
        // controls say up=true but action says stop
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 3, |row| {
            row["controls"]["up"] = serde_json::json!(true);
            row["controls"]["down"] = serde_json::json!(false);
            row["action"]["mv"] = serde_json::json!(0);
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(has_error(&o, "action") || has_error(&o, "control"), "{:?}", o.report.errors);

        // dyaw says +0.08 (yaw step +4) but action.yaw says 0 (centre)
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 3, |row| {
            row["dyaw"] = serde_json::json!(0.08);
            row["action"]["yaw"] = serde_json::json!(4);
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(has_error(&o, "yaw"), "{:?}", o.report.errors);

        // hotbar slot not aligned with action.hotbar
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 13, |row| {
            row["hotbar9"] = serde_json::json!(7);
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(has_error(&o, "hotbar") || has_error(&o, "slot"), "{:?}", o.report.errors);
    }

    #[test]
    fn sprint_and_aux1_are_equivalent_controls_for_buttons_and_idle() {
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 3, |row| {
            row["controls"]["aux1"] = serde_json::json!(false);
            row["controls"]["sprint"] = serde_json::json!(true);
            row["action"]["buttons"] = serde_json::json!(4);
        })
        .unwrap();
        fixture::refresh_byte_summaries(&mut files).unwrap();
        let o = validate_files(&files);
        assert!(o.report.passed, "{:?} {:?}", o.report.errors, o.report.consistency.disagreements);

        // A sprint control without the sprint button bit must fail just like aux1.
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 3, |row| {
            row["controls"]["aux1"] = serde_json::json!(false);
            row["controls"]["sprint"] = serde_json::json!(true);
            row["action"]["buttons"] = serde_json::json!(0);
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(has_error(&o, "action"), "{:?}", o.report.errors);

        // The direct derivation helper accepts either spelling.
        let aux1 = serde_json::json!({"aux1": true, "sprint": false});
        let sprint = serde_json::json!({"aux1": false, "sprint": true});
        let both = serde_json::json!({"aux1": true, "sprint": true});
        for controls in [&aux1, &sprint, &both] {
            assert_eq!(
                derive_action(controls.as_object(), 0.0, 0.0).3,
                4,
                "{controls}"
            );
        }

        // Sprinting with no movement or look input is not idle.
        let mut files = fixture::build_files(&FixtureSpec {
            rows: 200,
            ..FixtureSpec::default()
        })
        .unwrap();
        fixture::edit_rows(&mut files, |row| {
            row["controls"] = serde_json::json!({
                "up": false, "down": false, "left": false, "right": false,
                "jump": false, "sneak": false, "aux1": false, "sprint": true,
                "dig": false, "place": false
            });
            row["dyaw"] = serde_json::json!(0.0);
            row["dpitch"] = serde_json::json!(0.0);
            row["action"] = serde_json::json!({
                "mv": 0, "yaw": 4, "pitch": 2, "buttons": 4, "hotbar": 0
            });
            row["hotbar9"] = serde_json::json!(1);
        })
        .unwrap();
        fixture::refresh_byte_summaries(&mut files).unwrap();
        let o = validate_files(&files);
        assert!(o.report.passed, "{:?}", o.report.errors);
        assert_eq!(o.report.quality_signals.idle_rows, 0);
    }

    #[test]
    fn bad_view_rle_and_view_contract_fail() {
        let cases: Vec<(&str, Box<dyn Fn(&mut Value)>)> = vec![
            (
                "entity slot",
                Box::new(|row| {
                    row["view"]["id_runs"] = serde_json::json!([1296, 99]);
                }),
            ),
            (
                "odd",
                Box::new(|row| {
                    row["view"]["id_runs"] = serde_json::json!([1296, 1, 5]);
                }),
            ),
            (
                "sum",
                Box::new(|row| {
                    row["view"]["dist_runs"] = serde_json::json!([100, 1, 100, 2]);
                }),
            ),
            (
                "exceeds range",
                Box::new(|row| {
                    row["view"]["dist_runs"] = serde_json::json!([1296, 300]);
                }),
            ),
            (
                "center",
                Box::new(|row| {
                    row["view"]["center"] = serde_json::json!([1, 1]);
                }),
            ),
            (
                "dim",
                Box::new(|row| {
                    row["view"]["dim"] = serde_json::json!([48, 27]);
                    row["view"]["cells"] = serde_json::json!(1000);
                }),
            ),
            (
                "encoding",
                Box::new(|row| {
                    row["view"]["encoding"] = serde_json::json!("flat_v0");
                }),
            ),
        ];
        for (needle, mutate) in cases {
            let mut files = good_files();
            fixture::edit_row_at(&mut files, 2, |row| mutate(row)).unwrap();
            let o = validate_files(&files);
            assert!(!o.report.passed, "case {needle} should fail");
            assert!(
                has_error(&o, needle) || has_error(&o, "view"),
                "case {needle}: {:?}",
                o.report.errors
            );
        }
        // Missing pos / non-finite numbers.
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 3, |row| {
            row.as_object_mut().unwrap().remove("pos");
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(has_error(&o, "pos"), "{:?}", o.report.errors);

        // view_tick disagrees with tick.
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 2, |row| {
            row["view_tick"] = serde_json::json!(99);
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(has_error(&o, "view_tick"), "{:?}", o.report.errors);
    }

    #[test]
    fn tick_order_duplicates_and_bad_meta_fail() {
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 2, |row| {
            row["tick"] = serde_json::json!(1);
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(has_error(&o, "tick"), "{:?}", o.report.errors);

        // Wrong field type.
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 5, |row| {
            row["v"] = serde_json::json!(1);
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(has_error(&o, "v") || has_error(&o, "schema"), "{:?}", o.report.errors);

        // Unfinalized / mismatching take_uid in meta.
        let mut files = good_files();
        let mut meta: Value = serde_json::from_slice(&files["take/meta.json"]).unwrap();
        meta["finalized"] = serde_json::json!(false);
        meta["take_uid"] = serde_json::json!("00000000-0000-4000-8000-000000000000");
        files.insert("take/meta.json".into(), serde_json::to_vec(&meta).unwrap());
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(has_error(&o, "take"), "{:?}", o.report.errors);
        assert!(has_error(&o, "finalized"), "{:?}", o.report.errors);
    }

    #[test]
    fn report_and_manifest_disagreements_fail_consistency() {
        // validation/report.json reports the wrong row count.
        let mut files = good_files();
        let mut report: Value = serde_json::from_slice(&files["validation/report.json"]).unwrap();
        report["rows"] = serde_json::json!(23);
        report["view_pct"] = serde_json::json!(99.0);
        report["errors"] = serde_json::json!(3);
        files.insert("validation/report.json".into(), serde_json::to_vec(&report).unwrap());
        let o = validate_files(&files);
        assert!(!o.report.passed);
        assert!(!o.report.consistency.disagreements.is_empty());
        assert!(o
            .report
            .consistency
            .disagreements
            .iter()
            .any(|d| d.source == "validation/report.json" && d.field == "rows"));
        // Disagreements live in their own report section; `passed` fails.
        assert!(o.report.consistency.checked_report_json);

        // manifest.take / manifest.validation summaries disagree with rows.
        let mut files = good_files();
        let mut manifest = fixture::manifest_of(&files).unwrap();
        manifest["take"]["rows"] = serde_json::json!(20);
        manifest["take"]["quality"] = serde_json::json!("bad");
        manifest["validation"]["passed"] = serde_json::json!(false);
        manifest["validation"]["bytes"] = serde_json::json!(1);
        fixture::set_manifest(&mut files, &manifest).unwrap();
        let o = validate_files(&files);
        assert!(!o.report.passed);
        let dis = &o.report.consistency.disagreements;
        assert!(dis.iter().any(|d| d.source == "manifest.json take" && d.field == "rows"));
        assert!(dis.iter().any(|d| d.source == "manifest.json take" && d.field == "quality"));
        assert!(dis.iter().any(|d| d.source == "manifest.json validation" && d.field == "bytes"));
    }

    fn alert_codes(q: &QualitySignals) -> Vec<&str> {
        q.alerts.iter().map(|a| a.code.as_str()).collect()
    }

    #[test]
    fn good_fixture_has_no_quality_alerts_or_false_positives() {
        let o = validate_files(&good_files());
        let q = &o.report.quality_signals;
        assert!(q.alerts.is_empty(), "{:?}", q.alerts);
        assert_eq!(q.dead_rows, 0);
        assert_eq!(q.death_events, 0);
        assert_eq!(q.idle_rows, 0);
        assert_eq!(q.longest_idle_run, 0);
        assert_eq!(q.position_jumps, 0);
        assert_eq!(q.dimension_changes, 0);
        assert_eq!(q.action_change_rows, 23);
        assert_eq!(q.longest_same_action_run, 1);
        assert!(q.yaw_reversals > 0);
    }

    #[test]
    fn quality_alerts_cover_deaths_jumps_and_dimensions_without_blocking() {
        // Three rising death edges.
        let mut files = good_files();
        for tick in [2u64, 4, 6] {
            fixture::edit_row_at(&mut files, tick, |row| {
                row["br_flags"]["dead"] = serde_json::json!(true);
            })
            .unwrap();
        }
        fixture::refresh_byte_summaries(&mut files).unwrap();
        let o = validate_files(&files);
        assert!(o.report.passed, "{:?}", o.report.errors);
        let q = &o.report.quality_signals;
        assert_eq!(q.death_events, 3);
        assert_eq!(q.dead_rows, 3);
        assert!(alert_codes(q).contains(&"frequent_deaths"), "{:?}", q.alerts);

        // Three or more consecutive-row teleports (> 64 blocks).
        let mut files = good_files();
        fixture::edit_rows(&mut files, |row| {
            let tick = row["tick"].as_u64().unwrap();
            row["pos"]["x"] = serde_json::json!(if tick % 2 == 0 { 1000.0 } else { 0.0 });
        })
        .unwrap();
        fixture::refresh_byte_summaries(&mut files).unwrap();
        let o = validate_files(&files);
        assert!(o.report.passed, "{:?}", o.report.errors);
        let q = &o.report.quality_signals;
        assert!(q.position_jumps >= 3, "{q:?}");
        assert!(alert_codes(q).contains(&"position_jumps"), "{:?}", q.alerts);

        // Many dimension flips.
        let mut files = good_files();
        fixture::edit_rows(&mut files, |row| {
            let tick = row["tick"].as_u64().unwrap();
            row["br_dimension"] = serde_json::json!(if tick % 2 == 0 { "nether" } else { "overworld" });
        })
        .unwrap();
        fixture::refresh_byte_summaries(&mut files).unwrap();
        let o = validate_files(&files);
        assert!(o.report.passed, "{:?}", o.report.errors);
        let q = &o.report.quality_signals;
        assert_eq!(q.dimension_changes, 23);
        assert!(
            alert_codes(q).contains(&"frequent_dimension_changes"),
            "{:?}",
            q.alerts
        );
    }

    #[test]
    fn quality_alerts_cover_idle_repetition_and_yaw_flailing() {
        // 200 completely idle rows: long idle stretch and one repeated action.
        let mut files = fixture::build_files(&FixtureSpec {
            rows: 200,
            ..FixtureSpec::default()
        })
        .unwrap();
        fixture::edit_rows(&mut files, |row| {
            row["controls"] = serde_json::json!({
                "up": false, "down": false, "left": false, "right": false,
                "jump": false, "sneak": false, "aux1": false, "dig": false, "place": false
            });
            row["dyaw"] = serde_json::json!(0.0);
            row["dpitch"] = serde_json::json!(0.0);
            row["action"] = serde_json::json!({
                "mv": 0, "yaw": 4, "pitch": 2, "buttons": 0, "hotbar": 0
            });
            row["hotbar9"] = serde_json::json!(1);
        })
        .unwrap();
        fixture::refresh_byte_summaries(&mut files).unwrap();
        let o = validate_files(&files);
        assert!(o.report.passed, "{:?}", o.report.errors);
        let q = &o.report.quality_signals;
        assert_eq!(q.idle_rows, 200);
        assert_eq!(q.longest_idle_run, 200);
        assert_eq!(q.action_change_rows, 0);
        assert_eq!(q.longest_same_action_run, 200);
        let codes = alert_codes(q);
        assert!(codes.contains(&"long_idle_stretch"), "{:?}", q.alerts);
        assert!(codes.contains(&"repetitive_action"), "{:?}", q.alerts);

        // 200 rows holding the same movement input: repeated action only.
        let mut files = fixture::build_files(&FixtureSpec {
            rows: 200,
            ..FixtureSpec::default()
        })
        .unwrap();
        fixture::edit_rows(&mut files, |row| {
            row["controls"] = serde_json::json!({
                "up": true, "down": false, "left": false, "right": false,
                "jump": false, "sneak": false, "aux1": false, "dig": false, "place": false
            });
            row["dyaw"] = serde_json::json!(0.0);
            row["dpitch"] = serde_json::json!(0.0);
            row["action"] = serde_json::json!({
                "mv": 1, "yaw": 4, "pitch": 2, "buttons": 0, "hotbar": 0
            });
            row["hotbar9"] = serde_json::json!(1);
        })
        .unwrap();
        fixture::refresh_byte_summaries(&mut files).unwrap();
        let o = validate_files(&files);
        assert!(o.report.passed, "{:?}", o.report.errors);
        let q = &o.report.quality_signals;
        assert_eq!(q.idle_rows, 0);
        assert_eq!(q.longest_same_action_run, 200);
        assert_eq!(alert_codes(q), vec!["repetitive_action"]);

        // 200 rows of alternating yaw steps: rapid yaw flailing only.
        let mut files = fixture::build_files(&FixtureSpec {
            rows: 200,
            ..FixtureSpec::default()
        })
        .unwrap();
        fixture::edit_rows(&mut files, |row| {
            let tick = row["tick"].as_u64().unwrap();
            let positive = tick % 2 == 1;
            row["controls"] = serde_json::json!({
                "up": false, "down": false, "left": false, "right": false,
                "jump": false, "sneak": false, "aux1": false, "dig": false, "place": false
            });
            row["dyaw"] = serde_json::json!(if positive { 0.02 } else { -0.02 });
            row["dpitch"] = serde_json::json!(0.0);
            row["action"] = serde_json::json!({
                "mv": 0, "yaw": if positive { 5 } else { 3 }, "pitch": 2,
                "buttons": 0, "hotbar": 0
            });
            row["hotbar9"] = serde_json::json!(1);
        })
        .unwrap();
        fixture::refresh_byte_summaries(&mut files).unwrap();
        let o = validate_files(&files);
        assert!(o.report.passed, "{:?}", o.report.errors);
        let q = &o.report.quality_signals;
        assert_eq!(q.yaw_reversals, 199);
        assert_eq!(q.action_change_rows, 199);
        assert_eq!(q.longest_same_action_run, 1);
        assert_eq!(alert_codes(q), vec!["rapid_yaw_flailing"]);
    }

    #[test]
    fn quality_shard_merge_matches_sequential_observation() {
        // (dead, idle, action, yaw sign, position, dimension)
        type Step = (bool, bool, Option<u32>, Option<i8>, Option<[f64; 3]>, Option<&'static str>);
        let steps: Vec<Step> = vec![
            (true, false, Some(1), Some(1), Some([0.0, 0.0, 0.0]), Some("overworld")),
            (false, true, Some(1), Some(-1), Some([100.0, 0.0, 0.0]), Some("overworld")),
            (true, true, Some(1), Some(1), Some([100.0, 0.0, 0.0]), Some("nether")),
            (false, true, Some(2), None, None, None),
            (false, false, Some(2), Some(1), Some([300.0, 0.0, 0.0]), Some("nether")),
            (false, true, Some(2), Some(1), Some([300.0, 1.0, 0.0]), Some("nether")),
            (false, true, Some(2), Some(-1), Some([300.0, 1.0, 0.0]), Some("overworld")),
            (false, true, Some(3), Some(-1), Some([300.0, 1.0, 0.0]), Some("overworld")),
            (true, false, None, None, Some([300.0, 500.0, 0.0]), Some("end")),
            (false, true, Some(3), Some(1), Some([300.0, 500.0, 0.0]), Some("end")),
            (false, true, Some(3), Some(-1), Some([300.0, 500.0, 0.0]), Some("end")),
            (false, false, Some(4), None, Some([1000.0, 0.0, 0.0]), Some("overworld")),
        ];
        let observe = |acc: &mut QualityAcc, slice: &[Step]| {
            for &(dead, idle, action, yaw, pos, dim) in slice {
                acc.observe(dead, idle, action, yaw, pos, dim);
            }
        };
        let mut all = QualityAcc::default();
        observe(&mut all, &steps);
        let action_rows = steps.iter().filter(|s| s.2.is_some()).count() as u64;
        let distinct: BTreeSet<u32> = steps.iter().filter_map(|s| s.2).collect();
        let want = all.finish(steps.len() as u64, action_rows, distinct.len());
        assert_eq!(want.death_events, 3);
        assert!(want.alerts.iter().any(|a| a.code == "frequent_deaths"));
        assert!(want.alerts.iter().any(|a| a.code == "position_jumps"));
        let splits: Vec<Vec<usize>> = vec![
            vec![1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
            vec![3, 2, 4, 3],
            vec![6, 6],
            vec![5, 7],
            vec![2, 2, 2, 2, 2, 2],
        ];
        for chunks in splits {
            let mut merged = QualityAcc::default();
            let mut at = 0usize;
            for len in &chunks {
                let len = *len;
                let mut part = QualityAcc::default();
                observe(&mut part, &steps[at..at + len]);
                merged.merge(&part);
                at += len;
            }
            assert_eq!(at, steps.len());
            let got = merged.finish(steps.len() as u64, action_rows, distinct.len());
            assert_eq!(got, want, "split {chunks:?}");
        }
    }

    #[test]
    fn quality_signals_are_additive_and_old_reports_deserialize() {
        let report = validate_files(&good_files()).report;
        let mut v = serde_json::to_value(&report).unwrap();
        assert!(v.get("quality_signals").is_some());
        v.as_object_mut().unwrap().remove("quality_signals");
        let old: ValidationReport = serde_json::from_value(v).unwrap();
        assert_eq!(old.rows, 24);
        assert_eq!(old.quality_signals, QualitySignals::default());
        assert!(old.quality_signals.alerts.is_empty());

        let partial: QualitySignals =
            serde_json::from_value(serde_json::json!({"alerts": [{"code": "c", "message": "m"}]}))
                .unwrap();
        assert_eq!(partial.dead_rows, 0);
        assert_eq!(partial.alerts.len(), 1);
    }

    #[test]
    fn fused_leak_scan_matches_standalone_validation_and_leaks() {
        let mut files = good_files();
        fixture::edit_row_at(&mut files, 3, |row| {
            row["note"] = serde_json::json!("private note");
            row["diag"] = serde_json::json!("C:\\Users\\Alice\\AppData\\secret.txt");
        })
        .unwrap();
        files
            .get_mut("take/000002.jsonl")
            .unwrap()
            .extend_from_slice(b"{\"name\":\"raw\"\n\xff\xfe\n");
        let mut meta: Value = serde_json::from_slice(&files["take/meta.json"]).unwrap();
        meta["diag"] = serde_json::json!("C:\\Users\\Bob\\AppData\\x.txt");
        files.insert("take/meta.json".into(), serde_json::to_vec_pretty(&meta).unwrap());

        let dir = TempDir::new().unwrap();
        fixture::write_folder(&files, dir.path()).unwrap();
        let manifest = fixture::manifest_of(&files).ok();
        let plain_out = validate_take(dir.path(), manifest.as_ref(), MAX_PREVIEW_FRAMES);
        let plain_leaks = leaks::scan_leaks(dir.path());
        let (fused_out, fused_leaks) =
            validate_take_with_leaks(dir.path(), manifest.as_ref(), MAX_PREVIEW_FRAMES);
        assert_eq!(
            serde_json::to_value(&plain_out.report).unwrap(),
            serde_json::to_value(&fused_out.report).unwrap()
        );
        assert_eq!(
            serde_json::to_value(&plain_leaks).unwrap(),
            serde_json::to_value(&fused_leaks).unwrap()
        );
        let preview_info = |o: &ValidationOutput| -> Value {
            serde_json::to_value(o.preview.iter().map(|f| f.info()).collect::<Vec<_>>()).unwrap()
        };
        assert_eq!(preview_info(&plain_out), preview_info(&fused_out));
        assert_eq!(fused_leaks.scanned_files, 9);
        assert!(fused_leaks.critical_count >= 3, "{}", serde_json::to_string(&fused_leaks).unwrap());
        assert!(
            fused_leaks.findings.iter().any(|f| f.category == "row_note_field"),
            "{:?}",
            fused_leaks.findings
        );
        assert!(
            fused_leaks.findings.iter().any(|f| f.category == "non_utf8_row"),
            "{:?}",
            fused_leaks.findings
        );
        assert!(
            fused_leaks.findings.iter().any(|f| f.category == "meta_unexpected_field"),
            "{:?}",
            fused_leaks.findings
        );
    }

    #[test]
    fn parallel_validation_orders_cross_shard_errors_and_previews() {
        // Clean 48-row fixture: first 8 previews span shard 1 (6 frames) and
        // shard 2 (2 frames) in numeric shard/row order.
        let files = fixture::build_files(&FixtureSpec {
            rows: 48,
            ..FixtureSpec::default()
        })
        .unwrap();
        let o = validate_files(&files);
        assert!(o.report.passed, "{:?}", o.report.errors);
        let ticks: Vec<u64> = o.preview.iter().map(|f| f.tick).collect();
        assert_eq!(ticks, vec![2, 6, 10, 14, 18, 22, 26, 30]);

        // Cross-shard duplicate tick is spliced before later local errors and
        // before the finalize-time missing-ticks error.
        let mut files = fixture::build_files(&FixtureSpec {
            rows: 48,
            ..FixtureSpec::default()
        })
        .unwrap();
        fixture::edit_row_at(&mut files, 25, |row| {
            row["tick"] = serde_json::json!(24);
        })
        .unwrap();
        let dir = TempDir::new().unwrap();
        fixture::write_folder(&files, dir.path()).unwrap();
        let manifest = fixture::manifest_of(&files).ok();
        let a = validate_take(dir.path(), manifest.as_ref(), MAX_PREVIEW_FRAMES);
        let b = validate_take(dir.path(), manifest.as_ref(), MAX_PREVIEW_FRAMES);
        assert_eq!(
            serde_json::to_value(&a.report).unwrap(),
            serde_json::to_value(&b.report).unwrap()
        );
        assert_eq!(
            a.report.errors,
            vec![
                "take/000002.jsonl:1: duplicate tick 24".to_string(),
                "1 missing ticks, meta says 0 dropped".to_string(),
            ],
            "{:?}",
            a.report.errors
        );

        // Cross-shard slot alignment error lands at the first row of shard 2.
        let mut files = fixture::build_files(&FixtureSpec {
            rows: 48,
            ..FixtureSpec::default()
        })
        .unwrap();
        fixture::edit_rows(&mut files, |row| {
            if row["tick"].as_u64().unwrap() >= 25 {
                row["hotbar9"] = serde_json::json!(7);
            }
        })
        .unwrap();
        let o = validate_files(&files);
        assert_eq!(
            o.report.errors,
            vec![
                "take/000002.jsonl:1: slot alignment at tick 24: next hotbar9 7 != expected 4"
                    .to_string()
            ],
            "{:?}",
            o.report.errors
        );
    }

    #[test]
    fn parallel_validation_splices_boundary_error_at_error_cap() {
        let mut files = fixture::build_files(&FixtureSpec {
            rows: 400,
            ..FixtureSpec::default()
        })
        .unwrap();
        fixture::edit_rows(&mut files, |row| {
            let tick = row["tick"].as_u64().unwrap();
            if (2..=200).contains(&tick) {
                row["v"] = serde_json::json!(1);
            }
            if tick == 201 {
                row["tick"] = serde_json::json!(200);
            }
        })
        .unwrap();
        let dir = TempDir::new().unwrap();
        fixture::write_folder(&files, dir.path()).unwrap();
        let manifest = fixture::manifest_of(&files).ok();
        let a = validate_take(dir.path(), manifest.as_ref(), MAX_PREVIEW_FRAMES);
        let b = validate_take(dir.path(), manifest.as_ref(), MAX_PREVIEW_FRAMES);
        assert_eq!(a.report.errors, b.report.errors);
        assert_eq!(a.report.errors.len(), MAX_STORED_ERRORS);
        assert_eq!(a.report.errors_dropped, 1);
        assert_eq!(
            a.report.errors[MAX_STORED_ERRORS - 1],
            "take/000002.jsonl:1: duplicate tick 200"
        );
        assert!(a.report.errors[0].contains("row schema v Some(1) (want 2)"));
    }
}
