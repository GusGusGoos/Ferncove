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

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::util::{read_capped_to_string, strip_bom};
use crate::view::{decode_view_rle, PreviewFrame};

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
    if controls_bool(controls, "aux1") {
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

fn check_inventory(
    inv: &Value,
    where_: &str,
    errors: &mut Errors,
    items_out: &mut BTreeSet<String>,
) -> u64 {
    let Some(obj) = inv.as_object() else {
        errors.push(format!("{where_}: inventory_v2 is not an object"));
        return 0;
    };
    let main_size = obj.get("main_size").and_then(Value::as_u64).unwrap_or(0);
    let craft_size = obj.get("craft_size").and_then(Value::as_u64).unwrap_or(0);
    if main_size > 0 && main_size != 36 {
        errors.push(format!("{where_}: main_size {main_size} (want 36)"));
    }
    if craft_size > 0 && craft_size != 9 {
        errors.push(format!("{where_}: craft_size {craft_size} (want 9)"));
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
                    "{where_}: inventory_v2.{list} is neither an array nor null"
                ));
                &[]
            }
        };
        for item in items {
            stacks += 1;
            let Some(io) = item.as_object() else {
                errors.push(format!("{where_}: {list} stack is not an object"));
                continue;
            };
            let name = io.get("item").and_then(Value::as_str).unwrap_or("");
            let count = io.get("count").and_then(Value::as_u64).unwrap_or(0);
            let slot = io.get("slot").and_then(Value::as_u64).unwrap_or(0);
            if name.is_empty() || count == 0 {
                errors.push(format!(
                    "{where_}: empty {list} stack at slot {slot}"
                ));
            }
            if size > 0 && (slot == 0 || slot > size) {
                errors.push(format!(
                    "{where_}: {list} slot {slot} outside 1..={size}"
                ));
            }
            if !name.is_empty() && items_out.len() < MAX_TRACKED_TYPES {
                items_out.insert(name.to_string());
            }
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

/// Validate one extracted/read-only bundle work directory.
pub fn validate_take(
    work_dir: &Path,
    manifest: Option<&Value>,
    preview_limit: usize,
) -> ValidationOutput {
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
    let mut total_bytes = 0u64;
    let mut palette: BTreeSet<u32> = BTreeSet::new();
    let mut entities: BTreeSet<String> = BTreeSet::new();
    let mut item_types: BTreeSet<String> = BTreeSet::new();
    let mut dist = ActionDist::default();
    let mut distinct_codes: BTreeSet<(i64, i64, i64, i64, i64)> = BTreeSet::new();
    let mut preview: Vec<PreviewFrame> = Vec::new();
    let mut prev_tick: Option<u64> = None;
    let mut prev_slot: Option<(u64, u8, usize)> = None;
    let mut buf: Vec<u8> = Vec::new();

    for (_, path) in &shards {
        let shard_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "shard".into());
        total_bytes += fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let file = match File::open(path) {
            Ok(f) => f,
            Err(e) => {
                errors.push(format!("take/{shard_name}: unreadable ({})", e.kind()));
                continue;
            }
        };
        let mut reader = BufReader::new(file);
        let mut line_no = 0u64;
        loop {
            let read = match crate::util::read_line_capped(&mut reader, &mut buf, MAX_LINE_BYTES) {
                Ok(r) => r,
                Err(e) => {
                    errors.push(format!(
                        "take/{shard_name}: read error after line {line_no}: {}",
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
                        "take/{shard_name}:{line_no}: line exceeds the {MAX_LINE_BYTES} byte cap"
                    ));
                    continue;
                }
                crate::util::CappedLine::Line => {}
            }
            line_no += 1;
            let text = match std::str::from_utf8(&buf) {
                Ok(t) => t,
                Err(_) => {
                    errors.push(format!(
                        "take/{shard_name}:{line_no}: line is not valid UTF-8"
                    ));
                    continue;
                }
            };
            let line = text.trim();
            if line.is_empty() {
                continue;
            }
            let where_ = format!("take/{shard_name}:{line_no}");
            let value: Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(e) => {
                    errors.push(format!("{where_}: parse: {e}"));
                    continue;
                }
            };
            let Some(obj) = value.as_object() else {
                errors.push(format!("{where_}: parse: row is not a JSON object"));
                continue;
            };
            rows += 1;

            // Authored hint fields must never be recorded (dataset.rs rule).
            if ["task", "goal_dir", "goal_dist"]
                .iter()
                .any(|k| obj.get(*k).map(|v| !v.is_null()).unwrap_or(false))
            {
                errors.push(format!(
                    "{where_}: authored hint field (task/goal_dir/goal_dist) must not be recorded"
                ));
            }

            // Schema-2 contract (stricter than dataset.rs, which ignores v).
            let row_v = obj.get("v").and_then(Value::as_u64);
            if row_v != Some(2) {
                errors.push(format!("{where_}: row schema v {row_v:?} (want 2)"));
            }

            // Tick order (global across shards, therefore also per shard).
            let tick = obj.get("tick").and_then(Value::as_u64).unwrap_or(0);
            if tick == 0 {
                errors.push(format!("{where_}: tick 0 or missing"));
            }
            if let Some(prev) = prev_tick {
                if tick == prev {
                    errors.push(format!("{where_}: duplicate tick {tick}"));
                } else if tick < prev {
                    errors.push(format!(
                        "{where_}: tick went backwards {prev} -> {tick}"
                    ));
                } else if tick > prev + 1 {
                    tick_gaps += 1;
                    gap_ticks += tick - prev - 1;
                }
            }
            prev_tick = Some(tick);
            ticks = ticks.max(tick);

            // Basic player state fields must be present and finite.
            let pos_ok = obj
                .get("pos")
                .and_then(Value::as_object)
                .map(|p| {
                    ["x", "y", "z"]
                        .iter()
                        .all(|k| finite(p.get(*k)).is_some())
                })
                .unwrap_or(false);
            if !pos_ok {
                errors.push(format!("{where_}: pos missing or non-finite"));
            }
            if finite(obj.get("hp")).is_none() {
                errors.push(format!("{where_}: hp missing or non-finite"));
            }

            // Controls / look deltas.
            let controls = match obj.get("controls") {
                None | Some(Value::Null) => None,
                Some(Value::Object(m)) => Some(m),
                Some(_) => {
                    errors.push(format!("{where_}: controls is not an object"));
                    None
                }
            };
            let dyaw = match obj.get("dyaw") {
                None | Some(Value::Null) => 0.0,
                Some(v) => match finite(Some(v)) {
                    Some(f) => f,
                    None => {
                        errors.push(format!("{where_}: dyaw is not a finite number"));
                        0.0
                    }
                },
            };
            let dpitch = match obj.get("dpitch") {
                None | Some(Value::Null) => 0.0,
                Some(v) => match finite(Some(v)) {
                    Some(f) => f,
                    None => {
                        errors.push(format!("{where_}: dpitch is not a finite number"));
                        0.0
                    }
                },
            };
            let c_up = controls_bool(controls, "up");
            let c_down = controls_bool(controls, "down");
            let c_left = controls_bool(controls, "left");
            let c_right = controls_bool(controls, "right");
            if c_up || c_down || c_left || c_right {
                moving_rows += 1;
            }
            if dyaw.abs() > 1e-9 || dpitch.abs() > 1e-9 {
                looking_rows += 1;
            }
            if controls_bool(controls, "jump") {
                jump_rows += 1;
            }
            if controls_bool(controls, "dig") {
                dig_rows += 1;
            }
            if controls_bool(controls, "place") {
                place_rows += 1;
            }

            // Action: presence, integer types, ranges, agreement with controls.
            let mut action_hotbar: Option<u8> = None;
            match obj.get("action").and_then(Value::as_object) {
                None => {
                    errors.push(format!("{where_}: missing action"));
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
                                    "{where_}: action field {key} missing or not an integer"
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
                                "{where_}: action out of range mv={mv} yaw={yaw} pitch={pitch} buttons={buttons} hotbar={hotbar_v}"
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
                                    "{where_}: action (mv={mv}, yaw={yaw}, pitch={pitch}, buttons={buttons}) does not match controls/dyaw/dpitch (derived mv={dmv}, yaw={dyaw_a}, pitch={dpitch_a}, buttons={dbuttons})"
                                ));
                            }
                            action_hotbar = Some(hotbar_v as u8);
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
                            if distinct_codes.len() < 100_000 {
                                distinct_codes.insert((mv, yaw, pitch, buttons, hotbar_v));
                            }
                        }
                    }
                }
            }

            // Inventory sanity (dataset.rs check_inventory).
            if let Some(inv) = obj.get("inventory_v2").filter(|v| !v.is_null()) {
                inventory_stacks += check_inventory(inv, &where_, &mut errors, &mut item_types);
            }

            // Eye view (48x27 rle2_v1).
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
                    match decode_view_rle(view_val) {
                        Ok(decoded) => {
                            for &code in &decoded.codes {
                                if (1..=25).contains(&code) {
                                    palette.insert((code - 1) as u32);
                                }
                            }
                            for name in &decoded.entities {
                                if !name.is_empty() && entities.len() < MAX_TRACKED_TYPES {
                                    entities.insert(name.clone());
                                }
                            }
                            if row_view_tick != Some(decoded.tick) {
                                errors.push(format!(
                                    "{where_}: view_tick {row_view_tick:?} != view.tick {}",
                                    decoded.tick
                                ));
                            }
                            if preview.len() < preview_limit {
                                preview.push(PreviewFrame::from_decoded(
                                    decoded,
                                    tick,
                                    row_view_tick,
                                ));
                            }
                        }
                        Err(e) => errors.push(format!("{where_}: view: {e}")),
                    }
                }
                None => {
                    let has_view_tick = obj
                        .get("view_tick")
                        .map(|v| !v.is_null())
                        .unwrap_or(false);
                    if has_view_tick {
                        errors.push(format!("{where_}: view_tick without view"));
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
                        errors.push(format!("{where_}: vox16: {e}"));
                    }
                    if let Some(t) = obj.get("vox16_tick").and_then(Value::as_u64) {
                        if vox_tick != 0 && vox_tick != t {
                            errors.push(format!(
                                "{where_}: vox16_tick {t} != vox16.tick {vox_tick}"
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
                        errors.push(format!("{where_}: vox16_tick without vox16"));
                    }
                }
            }

            // Slot label must match the next row's observed hotbar slot.
            let hotbar9 = obj.get("hotbar9").and_then(Value::as_u64).unwrap_or(0) as usize;
            if let Some((prev_row_tick, prev_action_hotbar, prev_hotbar9)) = prev_slot {
                let expected = if prev_action_hotbar != 0 {
                    prev_action_hotbar as usize
                } else {
                    prev_hotbar9
                };
                if hotbar9 != expected {
                    errors.push(format!(
                        "{where_}: slot alignment at tick {prev_row_tick}: next hotbar9 {hotbar9} != expected {expected}"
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

    dist.distinct_codes = distinct_codes.len();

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

    ValidationReport {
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
        palette_ids: palette.into_iter().collect(),
        entity_types: entities.into_iter().collect(),
        item_types: item_types.into_iter().collect(),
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
        tick_hz: meta.tick_hz,
        meta_take_uid: meta.take_uid,
        meta_finalized: meta.finalized,
        consistency,
        validator_scope: VALIDATOR_SCOPE.to_string(),
    }
    .into_output(preview)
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
}
