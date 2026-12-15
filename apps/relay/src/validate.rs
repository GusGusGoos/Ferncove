//! Untrusted schema-2 PlayerState validation.
//!
//! Everything here treats its input as hostile: JSON depth/string/array/object
//! caps, finite-number checks, palette/RLE bounds, entity caps and tick
//! ordering.  Errors are static field-level codes, never observation data.

use serde_json::Value;
use std::fmt;

pub const STATE_SCHEMA: u64 = 2;
pub const OBS_VERSION: u64 = 2;

pub const MAX_DEPTH: usize = 24;
pub const MAX_STRING_BYTES: usize = 1024;
pub const MAX_ARRAY_LEN: usize = 8192;
pub const MAX_OBJECT_KEYS: usize = 128;
pub const MAX_NODES: usize = 100_000;
pub const MAX_ENTITIES: usize = 256;
pub const MAX_VIEW_CELLS: usize = 4096;
pub const MAX_VOX_DIM: usize = 64;
pub const MAX_INVENTORY_SLOTS: usize = 4096;
pub const MAX_ENTITY_STRING_BYTES: usize = 256;
pub const MAX_COORD: f64 = 1.0e9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError(pub &'static str);

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ValidationError {}

type VResult<T> = Result<T, ValidationError>;

fn err<T>(code: &'static str) -> VResult<T> {
    Err(ValidationError(code))
}

/// Generic structural limits for any untrusted JSON value: bounded depth,
/// string length, array length, object key count and total node count, and
/// only finite numbers.  JSON has no NaN/Infinity tokens, but out-of-range
/// exponents and implementation details are checked here as well.
pub fn check_json_limits(root: &Value) -> VResult<()> {
    let mut stack: Vec<(&Value, usize)> = vec![(root, 0)];
    let mut nodes = 0usize;
    while let Some((value, depth)) = stack.pop() {
        nodes += 1;
        if nodes > MAX_NODES {
            return err("too_many_nodes");
        }
        if depth > MAX_DEPTH {
            return err("json_too_deep");
        }
        match value {
            Value::Null | Value::Bool(_) => {}
            Value::Number(n) => match n.as_f64() {
                Some(f) if f.is_finite() => {}
                _ => return err("non_finite_number"),
            },
            Value::String(s) => {
                if s.len() > MAX_STRING_BYTES {
                    return err("string_too_long");
                }
            }
            Value::Array(a) => {
                if a.len() > MAX_ARRAY_LEN {
                    return err("array_too_long");
                }
                for child in a {
                    stack.push((child, depth + 1));
                }
            }
            Value::Object(o) => {
                if o.len() > MAX_OBJECT_KEYS {
                    return err("too_many_object_keys");
                }
                for (k, child) in o {
                    if k.len() > MAX_ENTITY_STRING_BYTES {
                        return err("key_too_long");
                    }
                    stack.push((child, depth + 1));
                }
            }
        }
    }
    Ok(())
}

/// Parse and validate a raw schema-2 player state JSON document, returning
/// `(player_name, tick)` from the same parse (avoids parsing twice when the
/// relay checks the configured player or the observer extracts mirror
/// metadata).
pub fn validate_player_state_str_meta(text: &str) -> VResult<(String, u64)> {
    let value: Value = serde_json::from_str(text).map_err(|_| ValidationError("invalid_json"))?;
    validate_player_state(&value)?;
    let name = value
        .get("player_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let tick = value.get("tick").and_then(Value::as_u64).unwrap_or(0);
    Ok((name, tick))
}

/// Parse and validate a raw schema-2 player state JSON document.
pub fn validate_player_state_str(text: &str) -> VResult<()> {
    validate_player_state_str_meta(text).map(|_| ())
}

/// Validate an already parsed JSON value as a schema-2 player state.
pub fn validate_player_state(root: &Value) -> VResult<()> {
    check_json_limits(root)?;
    let m = as_object(root, "state_not_object")?;

    match m.get("schema").and_then(Value::as_u64) {
        Some(STATE_SCHEMA) => {}
        _ => return err("bad_schema"),
    }
    match m.get("obs_version").and_then(Value::as_u64) {
        Some(OBS_VERSION) => {}
        _ => return err("bad_obs_version"),
    }
    if m.get("mode").and_then(Value::as_str) != Some("player") {
        return err("bad_mode");
    }
    // player_name may be empty only for an explicitly disconnected document.
    let connected = match m.get("player_connected").and_then(Value::as_bool) {
        Some(b) => b,
        None => return err("bad_player_connected"),
    };
    // `player_name` may be omitted only in a minimal disconnected document
    // (PlayerState defaults it to ""), never in a connected one.
    let name = match m.get("player_name") {
        None => "",
        Some(v) => v.as_str().ok_or(ValidationError("bad_player_name"))?,
    };
    if name.len() > 64 || name.chars().any(|c| c.is_control()) {
        return err("bad_player_name");
    }
    if connected && name.is_empty() {
        return err("bad_player_name");
    }
    let tick = req_u64(m, "tick")?;

    opt_finite(m, "server_time", 0.0, 1.0e12)?;
    opt_finite(m, "tod", 0.0, 1.0)?;
    if let Some(day) = m.get("day_count") {
        if !day.is_null() && day.as_u64().map(|d| d > u32::MAX as u64).unwrap_or(true) {
            return err("bad_day_count");
        }
    }
    opt_u64(m, "t_us")?;

    if let Some(v) = m.get("pos") {
        validate_vec3(v, MAX_COORD, "bad_pos")?;
    }
    if let Some(v) = m.get("vel") {
        validate_vec3(v, MAX_COORD, "bad_vel")?;
    }
    if let Some(v) = m.get("look") {
        validate_vec3(v, 2.0, "bad_look")?;
    }
    if let Some(v) = m.get("eye") {
        validate_vec3(v, MAX_COORD, "bad_eye")?;
    }
    opt_finite_abs(m, "yaw", 1.0e6)?;
    opt_finite_abs(m, "pitch", 1.0e6)?;

    for key in [
        "hp",
        "hp_max",
        "breath",
        "breath_max",
        "hunger",
        "saturation",
        "exhaustion",
        "food",
    ] {
        if let Some(v) = m.get(key) {
            if v.is_null() {
                // `breath`, `hunger`, `saturation`, `exhaustion`, `food` are
                // legitimately null when the mod is absent.
                continue;
            }
            let x = finite_f64(v, "bad_vital")?;
            if !(-1.0e6..=1.0e6).contains(&x) {
                return err("vital_out_of_range");
            }
        }
    }
    if let Some(v) = m.get("xp") {
        if !v.is_null() && !v.is_i64() && !v.is_u64() {
            return err("bad_xp");
        }
    }
    for key in ["hunger_model", "gamemode", "dimension"] {
        if let Some(v) = m.get(key) {
            if !v.is_null() {
                let s = v.as_str().ok_or(ValidationError("bad_string_field"))?;
                if s.len() > 64 || s.chars().any(|c| c.is_control()) {
                    return err("bad_string_field");
                }
            }
        }
    }

    if let Some(v) = m.get("controls") {
        if !v.is_null() {
            validate_controls(v)?;
        }
    }
    if let Some(v) = m.get("flags") {
        if !v.is_null() {
            validate_flags(v)?;
        }
    }
    if let Some(v) = m.get("target") {
        if !v.is_null() {
            validate_target(v)?;
        }
    }
    if let Some(v) = m.get("wielded") {
        if !v.is_null() {
            validate_stack(v)?;
        }
    }
    opt_u64(m, "wield_index")?;
    if let Some(v) = m.get("hotbar9") {
        if !v.is_null() {
            let a = v.as_array().ok_or(ValidationError("bad_hotbar9"))?;
            if a.len() > 64 {
                return err("bad_hotbar9");
            }
            for item in a {
                if !item.is_null() {
                    validate_stack(item)?;
                }
            }
        }
    }
    if let Some(v) = m.get("inventory_v2") {
        if !v.is_null() {
            validate_inventory(v)?;
        }
    }
    if let Some(v) = m.get("errors") {
        if !v.is_null() {
            let a = v.as_array().ok_or(ValidationError("bad_errors"))?;
            if a.len() > 64 {
                return err("bad_errors");
            }
            for item in a {
                let s = item.as_str().ok_or(ValidationError("bad_errors"))?;
                if s.len() > 256 || s.chars().any(|c| c.is_control()) {
                    return err("bad_errors");
                }
            }
        }
    }

    // Top-level capture markers.
    let view_tick = opt_u64(m, "view_tick")?;
    let vox16_tick = opt_u64(m, "vox16_tick")?;
    if let Some(vt) = view_tick {
        if vt > tick {
            return err("view_tick_ahead");
        }
    }
    if let Some(vt) = vox16_tick {
        if vt > tick {
            return err("vox16_tick_ahead");
        }
    }
    // Auxiliary view_* top-level summary fields, present on capture ticks.
    for key in ["view_dim", "view_fov"] {
        if let Some(v) = m.get(key) {
            let a = v.as_array().ok_or(ValidationError("bad_view_summary"))?;
            if a.len() != 2 {
                return err("bad_view_summary");
            }
            for x in a {
                let n = finite_f64(x, "bad_view_summary")?;
                if n < 0.0 || n > 1.0e6 {
                    return err("bad_view_summary");
                }
            }
        }
    }
    opt_finite(m, "view_range", 0.0, 1.0e6)?;
    if let Some(v) = m.get("view_encoding") {
        if !v.is_null() && v.as_str() != Some("rle2_v1") {
            return err("bad_view_encoding");
        }
    }

    if let Some(v) = m.get("view") {
        if !v.is_null() {
            validate_view(v, tick, view_tick)?;
        }
    }
    if let Some(v) = m.get("vox16") {
        if !v.is_null() {
            validate_vox16(v, tick)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Field validators
// ---------------------------------------------------------------------------

fn as_object<'a>(v: &'a Value, code: &'static str) -> VResult<&'a serde_json::Map<String, Value>> {
    v.as_object().ok_or(ValidationError(code))
}

fn finite_f64(v: &Value, code: &'static str) -> VResult<f64> {
    match v.as_f64() {
        Some(f) if f.is_finite() => Ok(f),
        _ => err(code),
    }
}

fn req_u64(m: &serde_json::Map<String, Value>, key: &'static str) -> VResult<u64> {
    m.get(key).and_then(Value::as_u64).ok_or(ValidationError(key))
}

fn opt_u64(m: &serde_json::Map<String, Value>, key: &'static str) -> VResult<Option<u64>> {
    match m.get(key) {
        None => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or(ValidationError(key)),
    }
}

fn opt_finite(
    m: &serde_json::Map<String, Value>,
    key: &'static str,
    min: f64,
    max: f64,
) -> VResult<()> {
    if let Some(v) = m.get(key) {
        let x = finite_f64(v, key)?;
        if x < min || x > max {
            return err(key);
        }
    }
    Ok(())
}

fn opt_finite_abs(m: &serde_json::Map<String, Value>, key: &'static str, max_abs: f64) -> VResult<()> {
    opt_finite(m, key, -max_abs, max_abs)
}

fn validate_vec3(v: &Value, max_abs: f64, code: &'static str) -> VResult<()> {
    let m = as_object(v, code)?;
    if m.len() > 16 {
        return err(code);
    }
    for axis in ["x", "y", "z"] {
        let n = m.get(axis).ok_or(ValidationError(code))?;
        let x = finite_f64(n, code)?;
        if x.abs() > max_abs {
            return err(code);
        }
    }
    Ok(())
}

fn validate_stack(v: &Value) -> VResult<()> {
    let m = as_object(v, "bad_stack")?;
    let name = m.get("name").and_then(Value::as_str).ok_or(ValidationError("bad_stack"))?;
    if name.len() > 256 || name.chars().any(|c| c.is_control()) {
        return err("bad_stack");
    }
    for key in ["count", "wear"] {
        if let Some(x) = m.get(key) {
            if x.as_u64().map(|n| n > 1_000_000).unwrap_or(true) {
                return err("bad_stack");
            }
        }
    }
    Ok(())
}

fn validate_slot_list(v: &Value) -> VResult<()> {
    let m = as_object(v, "bad_slot_list")?;
    let items = m
        .get("items")
        .and_then(Value::as_array)
        .ok_or(ValidationError("bad_slot_list"))?;
    if items.len() > MAX_INVENTORY_SLOTS {
        return err("bad_slot_list");
    }
    if let Some(size) = m.get("size") {
        let size = size.as_u64().ok_or(ValidationError("bad_slot_list"))?;
        if size as usize != items.len() {
            return err("slot_size_mismatch");
        }
    }
    if let Some(width) = m.get("width") {
        let width = width.as_u64().ok_or(ValidationError("bad_slot_list"))?;
        if width as usize > MAX_INVENTORY_SLOTS {
            return err("bad_slot_list");
        }
    }
    for item in items {
        if !item.is_null() {
            validate_stack(item)?;
        }
    }
    Ok(())
}

fn validate_inventory(v: &Value) -> VResult<()> {
    let m = as_object(v, "bad_inventory")?;
    for key in ["main", "craft", "armor", "offhand", "hand"] {
        if let Some(list) = m.get(key) {
            if !list.is_null() {
                validate_slot_list(list)?;
            }
        }
    }
    Ok(())
}

fn validate_controls(v: &Value) -> VResult<()> {
    let m = as_object(v, "bad_controls")?;
    for key in [
        "up", "down", "left", "right", "jump", "sneak", "dig", "place", "LMB", "RMB", "aux1",
        "zoom",
    ] {
        if let Some(x) = m.get(key) {
            if !x.is_boolean() {
                return err("bad_controls");
            }
        }
    }
    for key in ["movement_x", "movement_y"] {
        if let Some(x) = m.get(key) {
            let n = finite_f64(x, "bad_controls")?;
            if !(-1.0e6..=1.0e6).contains(&n) {
                return err("bad_controls");
            }
        }
    }
    Ok(())
}

fn validate_flags(v: &Value) -> VResult<()> {
    let m = as_object(v, "bad_flags")?;
    for key in [
        "on_ground", "in_water", "in_lava", "dead", "fly", "sleep", "sneak", "sprint",
    ] {
        if let Some(x) = m.get(key) {
            if !x.is_boolean() {
                return err("bad_flags");
            }
        }
    }
    Ok(())
}

fn validate_target(v: &Value) -> VResult<()> {
    let m = as_object(v, "bad_target")?;
    for key in ["hit", "in_reach"] {
        if let Some(x) = m.get(key) {
            if !x.is_boolean() {
                return err("bad_target");
            }
        }
    }
    for key in ["kind", "name", "guid", "itemstring"] {
        if let Some(x) = m.get(key) {
            if !x.is_null() {
                let s = x.as_str().ok_or(ValidationError("bad_target"))?;
                if s.len() > MAX_ENTITY_STRING_BYTES || s.chars().any(|c| c.is_control()) {
                    return err("bad_target");
                }
            }
        }
    }
    if let Some(x) = m.get("pos") {
        if !x.is_null() {
            validate_vec3(x, MAX_COORD, "bad_target")?;
        }
    }
    if let Some(x) = m.get("distance") {
        if !x.is_null() {
            let d = finite_f64(x, "bad_target")?;
            if !(0.0..=MAX_COORD).contains(&d) {
                return err("bad_target");
            }
        }
    }
    Ok(())
}

fn validate_view(v: &Value, state_tick: u64, top_view_tick: Option<u64>) -> VResult<()> {
    let m = as_object(v, "bad_view")?;
    let tick = req_u64(m, "tick")?;
    if tick > state_tick {
        return err("view_tick_ahead");
    }
    if let Some(vt) = top_view_tick {
        if vt != tick {
            return err("view_tick_mismatch");
        }
    }
    if m.get("encoding").and_then(Value::as_str) != Some("rle2_v1") {
        return err("bad_view_encoding");
    }
    let dim = pair_u64(m, "dim")?;
    let (w, h) = (dim[0], dim[1]);
    if w == 0 || h == 0 {
        return err("bad_view_dim");
    }
    let cells = (w as usize)
        .checked_mul(h as usize)
        .ok_or(ValidationError("bad_view_dim"))?;
    if cells > MAX_VIEW_CELLS {
        return err("bad_view_dim");
    }
    if m.get("cells").and_then(Value::as_u64) != Some(cells as u64) {
        return err("bad_view_cells");
    }
    let fov = match m.get("fov").and_then(Value::as_array) {
        Some(a) if a.len() == 2 => a,
        _ => return err("bad_view_fov"),
    };
    for x in fov {
        let f = finite_f64(x, "bad_view_fov")?;
        if !(f > 0.0 && f <= 360.0) {
            return err("bad_view_fov");
        }
    }
    let range = m
        .get("range")
        .ok_or(ValidationError("bad_view_range"))
        .and_then(|x| finite_f64(x, "bad_view_range"))?;
    if !(range > 0.0 && range <= 512.0) {
        return err("bad_view_range");
    }
    let center = pair_u64(m, "center")?;
    // The centre cell must be the exact look ray: floor((dim + 1) / 2).
    let want_center = [((w + 1) / 2) as usize, ((h + 1) / 2) as usize];
    if center[0] as usize != want_center[0]
        || center[1] as usize != want_center[1]
        || center[0] as usize > w as usize
        || center[1] as usize > h as usize
    {
        return err("bad_view_center");
    }
    // The bridge omits `entities` when the table is empty (serde default).
    let entities: &[Value] = match m.get("entities") {
        None => &[],
        Some(v) => v.as_array().ok_or(ValidationError("bad_view_entities"))?,
    };
    if entities.len() > MAX_ENTITIES {
        return err("too_many_entities");
    }
    for e in entities {
        let em = as_object(e, "bad_view_entity")?;
        let name = em
            .get("name")
            .and_then(Value::as_str)
            .ok_or(ValidationError("bad_view_entity"))?;
        if name.is_empty()
            || name.len() > MAX_ENTITY_STRING_BYTES
            || name.chars().any(|c| c.is_control())
        {
            return err("bad_view_entity");
        }
        for key in ["guid", "itemstring"] {
            if let Some(x) = em.get(key) {
                if !x.is_null() {
                    let s = x.as_str().ok_or(ValidationError("bad_view_entity"))?;
                    if s.len() > MAX_ENTITY_STRING_BYTES || s.chars().any(|c| c.is_control()) {
                        return err("bad_view_entity");
                    }
                }
            }
        }
    }
    let max_code = 25i64 + entities.len() as i64;
    check_view_runs(
        m.get("id_runs"),
        cells,
        "bad_view_id_runs",
        max_code,
        "view_entity_code_oob",
    )?;
    let max_q = (range * 4.0).round() as i64;
    check_view_runs(
        m.get("dist_runs"),
        cells,
        "bad_view_dist_runs",
        max_q,
        "view_distance_oob",
    )?;
    if let Some(ms) = m.get("ms") {
        let x = finite_f64(ms, "bad_view_ms")?;
        if !(0.0..=60_000.0).contains(&x) {
            return err("bad_view_ms");
        }
    }
    Ok(())
}

fn pair_u64(m: &serde_json::Map<String, Value>, key: &'static str) -> VResult<[u64; 2]> {
    let a = m
        .get(key)
        .and_then(Value::as_array)
        .ok_or(ValidationError(key))?;
    if a.len() != 2 {
        return err(key);
    }
    let x = a[0].as_u64().ok_or(ValidationError(key))?;
    let y = a[1].as_u64().ok_or(ValidationError(key))?;
    Ok([x, y])
}

/// Validate an `[count, value, ...]` RLE stream without expanding it into a
/// temporary cell vector: enforce even length, a bounded pair count,
/// non-negative values, an exact sum of `cells`, and finally the value cap.
fn check_view_runs(
    v: Option<&Value>,
    cells: usize,
    code: &'static str,
    max_value: i64,
    oob_code: &'static str,
) -> VResult<()> {
    let runs = v
        .and_then(Value::as_array)
        .ok_or(ValidationError(code))?;
    if runs.len() % 2 != 0 {
        return err(code);
    }
    // At most one pair per cell keeps zero-count padding bounded.
    if runs.len() / 2 > cells {
        return err(code);
    }
    let mut sum = 0usize;
    for pair in runs.chunks_exact(2) {
        let count = int_nonneg(&pair[0], code)?;
        let _ = int_nonneg(&pair[1], code)?;
        let count = usize::try_from(count).map_err(|_| ValidationError(code))?;
        if count > cells - sum {
            return err(code);
        }
        sum += count;
    }
    if sum != cells {
        return err(code);
    }
    for pair in runs.chunks_exact(2) {
        let value = int_nonneg(&pair[1], oob_code)?;
        if value > max_value {
            return err(oob_code);
        }
    }
    Ok(())
}

fn int_nonneg(v: &Value, code: &'static str) -> VResult<i64> {
    match v.as_i64() {
        Some(x) if x >= 0 => Ok(x),
        _ => err(code),
    }
}

fn validate_vox16(v: &Value, state_tick: u64) -> VResult<()> {
    let m = as_object(v, "bad_vox16")?;
    let dim = m
        .get("dim")
        .and_then(Value::as_u64)
        .ok_or(ValidationError("bad_vox16"))?;
    if dim == 0 || dim as usize > MAX_VOX_DIM {
        return err("bad_vox16_dim");
    }
    let dim = dim as usize;
    let cells = dim
        .checked_mul(dim)
        .and_then(|n| n.checked_mul(dim))
        .ok_or(ValidationError("bad_vox16_dim"))?;
    let runs = m
        .get("runs")
        .and_then(Value::as_array)
        .ok_or(ValidationError("bad_vox16_runs"))?;
    if runs.len() % 2 != 0 {
        return err("bad_vox16_runs");
    }
    if runs.len() / 2 > cells {
        return err("bad_vox16_runs");
    }
    let mut sum = 0usize;
    for pair in runs.chunks_exact(2) {
        let count = int_nonneg(&pair[0], "bad_vox16_runs")?;
        let id = int_nonneg(&pair[1], "bad_vox16_runs")?;
        if id > i32::MAX as i64 {
            return err("bad_vox16_runs");
        }
        let count = usize::try_from(count).map_err(|_| ValidationError("bad_vox16_runs"))?;
        if count > cells - sum {
            return err("vox16_rle_overrun");
        }
        sum += count;
    }
    if sum != cells {
        return err("vox16_rle_underrun");
    }
    if let Some(min) = m.get("min") {
        let a = min.as_array().ok_or(ValidationError("bad_vox16_min"))?;
        if a.len() != 3 {
            return err("bad_vox16_min");
        }
        for x in a {
            let n = x.as_i64().ok_or(ValidationError("bad_vox16_min"))?;
            if n < i32::MIN as i64 || n > i32::MAX as i64 {
                return err("bad_vox16_min");
            }
        }
    }
    if let Some(x) = m.get("missing") {
        if x.as_u64().map(|n| n > u32::MAX as u64).unwrap_or(true) {
            return err("bad_vox16");
        }
    }
    if let Some(x) = m.get("ok") {
        if !x.is_boolean() {
            return err("bad_vox16");
        }
    }
    if let Some(tick) = m.get("tick") {
        let t = tick.as_u64().ok_or(ValidationError("bad_vox16"))?;
        if t > state_tick {
            return err("vox16_tick_ahead");
        }
    }
    if let Some(x) = m.get("content_map_ver") {
        if x.as_u64().map(|n| n > u32::MAX as u64).unwrap_or(true) {
            return err("bad_vox16");
        }
    }
    if let Some(x) = m.get("light_available") {
        if !x.is_boolean() {
            return err("bad_vox16");
        }
    }
    if let Some(x) = m.get("reason") {
        let s = x.as_str().ok_or(ValidationError("bad_vox16"))?;
        if s.len() > 256 || s.chars().any(|c| c.is_control()) {
            return err("bad_vox16");
        }
    }
    Ok(())
}

/// Minimal schema-2 disconnected state written when the relay is unreachable,
/// stale or delivers invalid data.  It contains only observation-schema fields:
/// no tokens, relay URLs, transport metadata or untrusted payload fragments.
pub fn disconnected_state_json(player_name: &str, tick: u64) -> Vec<u8> {
    // The validator caps player_name at 64 *bytes*; truncate on a UTF-8
    // character boundary so non-ASCII names still produce a valid document.
    let mut name = String::new();
    for c in player_name.chars().filter(|c| !c.is_control()) {
        if name.len() + c.len_utf8() > 64 {
            break;
        }
        name.push(c);
    }
    let value = serde_json::json!({
        "schema": 2,
        "obs_version": 2,
        "mode": "player",
        "player_name": name,
        "player_connected": false,
        "tick": tick,
        "errors": [],
    });
    let mut bytes = serde_json::to_vec(&value).expect("minimal disconnected state serializes");
    bytes.push(b'\n');
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;

    fn evidence(rel: &str) -> String {
        let p: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("player-bridge-test")
            .join(rel);
        fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
    }

    use std::path::Path;

    fn sample() -> Value {
        serde_json::from_str(&evidence("evidence-state.json")).unwrap()
    }

    fn wall() -> Value {
        serde_json::from_str(&evidence("view-test/evidence-view-wall.json")).unwrap()
    }

    #[test]
    fn accepts_realistic_live_state_and_all_view_fixtures() {
        for rel in [
            "evidence-state.json",
            "view-test/evidence-view-sky.json",
            "view-test/evidence-view-wall.json",
            "view-test/evidence-view-yaw.json",
            "view-test/evidence-view-entity.json",
        ] {
            let text = evidence(rel);
            validate_player_state_str(&text)
                .unwrap_or_else(|e| panic!("fixture {rel} must validate: {e}"));
        }
    }

    #[test]
    fn accepts_realistic_48x27_fixture_and_decodes_center() {
        let v = wall();
        let view = &v["view"];
        assert_eq!(view["dim"], json!([48, 27]));
        assert_eq!(view["cells"], json!(1296));
        assert_eq!(view["center"], json!([24, 14]));
        validate_player_state(&v).unwrap();
    }

    #[test]
    fn rejects_bad_top_level_schema_fields() {
        let mut v = sample();
        v["schema"] = json!(1);
        assert_eq!(validate_player_state(&v), Err(ValidationError("bad_schema")));

        let mut v = sample();
        v["obs_version"] = json!(1);
        assert!(validate_player_state(&v).is_err());

        let mut v = sample();
        v["mode"] = json!("npc");
        assert!(validate_player_state(&v).is_err());

        let mut v = sample();
        v["player_connected"] = json!("yes");
        assert!(validate_player_state(&v).is_err());

        let mut v = sample();
        v.as_object_mut().unwrap().remove("tick");
        assert!(validate_player_state(&v).is_err());
    }

    #[test]
    fn rejects_non_finite_and_out_of_range_numbers() {
        assert!(validate_player_state_str(
            r#"{"schema":2,"obs_version":2,"mode":"player","player_name":"bot","player_connected":false,"tick":0,"server_time":NaN}"#
        )
        .is_err());
        assert!(validate_player_state_str(
            r#"{"schema":2,"obs_version":2,"mode":"player","player_name":"bot","player_connected":false,"tick":0,"server_time":1e400}"#
        )
        .is_err());
        let mut v = sample();
        v["pos"]["x"] = json!(1.0e12);
        assert!(validate_player_state(&v).is_err());
        let mut v = sample();
        v["hp"] = json!(1.0e9);
        assert!(validate_player_state(&v).is_err());
    }

    #[test]
    fn rejects_view_rle_and_bounds_violations() {
        // Odd runs.
        let mut v = wall();
        v["view"]["id_runs"].as_array_mut().unwrap().pop();
        assert!(validate_player_state(&v).is_err());

        // Overrun.
        let mut v = wall();
        v["view"]["dist_runs"][0] = json!(v["view"]["dist_runs"][0].as_i64().unwrap() + 1);
        assert_eq!(validate_player_state(&v), Err(ValidationError("bad_view_dist_runs")));

        // Underrun (count too small, still even).
        let mut v = wall();
        v["view"]["id_runs"][0] = json!(v["view"]["id_runs"][0].as_i64().unwrap() - 1);
        assert!(validate_player_state(&v).is_err());

        // Negative count / value.
        let mut v = wall();
        v["view"]["id_runs"][0] = json!(-1);
        assert!(validate_player_state(&v).is_err());

        // Unknown encoding.
        let mut v = wall();
        v["view"]["encoding"] = json!("flat");
        assert_eq!(validate_player_state(&v), Err(ValidationError("bad_view_encoding")));

        // Entity code without an entity table.
        let mut v = wall();
        v["view"]["entities"] = json!([]);
        v["view"]["id_runs"] = json!([1296, 26]);
        assert_eq!(validate_player_state(&v), Err(ValidationError("view_entity_code_oob")));

        // Distance above range*4.
        let mut v = wall();
        v["view"]["dist_runs"] = json!([1296, 257]);
        assert_eq!(validate_player_state(&v), Err(ValidationError("view_distance_oob")));

        // Wrong centre.
        let mut v = wall();
        v["view"]["center"] = json!([23, 14]);
        assert_eq!(validate_player_state(&v), Err(ValidationError("bad_view_center")));

        // Wrong cells.
        let mut v = wall();
        v["view"]["cells"] = json!(1295);
        assert!(validate_player_state(&v).is_err());

        // Too many entities.
        let mut v = wall();
        let ent = json!({"name": "mobs_mc:chicken", "guid": null, "itemstring": null});
        v["view"]["entities"] = Value::Array(vec![ent; MAX_ENTITIES + 1]);
        assert_eq!(validate_player_state(&v), Err(ValidationError("too_many_entities")));
    }

    #[test]
    fn rejects_view_tick_ahead_of_state_or_mismatched() {
        let mut v = wall();
        let t = v["tick"].as_u64().unwrap();
        v["view"]["tick"] = json!(t + 1);
        assert_eq!(validate_player_state(&v), Err(ValidationError("view_tick_ahead")));

        let mut v = wall();
        let vt = v["view"]["tick"].as_u64().unwrap();
        v["view_tick"] = json!(vt + 1);
        assert_eq!(validate_player_state(&v), Err(ValidationError("view_tick_ahead")));

        let mut v = wall();
        let vt = v["view"]["tick"].as_u64().unwrap();
        v["view_tick"] = json!(vt.saturating_sub(1));
        assert_eq!(validate_player_state(&v), Err(ValidationError("view_tick_mismatch")));
    }

    #[test]
    fn rejects_bad_vox16_rle_dim_and_ticks() {
        let v = sample();

        // Odd runs.
        let mut bad = v.clone();
        bad["vox16"]["runs"].as_array_mut().unwrap().pop();
        assert_eq!(validate_player_state(&bad), Err(ValidationError("bad_vox16_runs")));

        // Underrun.
        let mut bad = v.clone();
        bad["vox16"]["runs"] = json!([1, 7]);
        bad["vox16"]["dim"] = json!(2);
        assert_eq!(validate_player_state(&bad), Err(ValidationError("vox16_rle_underrun")));

        // Overrun.
        let mut bad = v.clone();
        bad["vox16"]["dim"] = json!(2);
        bad["vox16"]["runs"] = json!([9, 1]);
        assert_eq!(validate_player_state(&bad), Err(ValidationError("vox16_rle_overrun")));

        // Negative count / id.
        let mut bad = v.clone();
        let first = bad["vox16"]["runs"][0].as_i64().unwrap();
        bad["vox16"]["runs"][0] = json!(-first);
        assert_eq!(validate_player_state(&bad), Err(ValidationError("bad_vox16_runs")));
        let mut bad = v.clone();
        bad["vox16"]["runs"][1] = json!(-1);
        assert_eq!(validate_player_state(&bad), Err(ValidationError("bad_vox16_runs")));

        // Dim 0 and dim above 64.
        let mut bad = v.clone();
        bad["vox16"]["dim"] = json!(0);
        assert!(validate_player_state(&bad).is_err());
        let mut bad = v.clone();
        bad["vox16"]["dim"] = json!(65);
        assert_eq!(validate_player_state(&bad), Err(ValidationError("bad_vox16_dim")));

        // Tick ahead.
        let mut bad = v.clone();
        let t = bad["tick"].as_u64().unwrap();
        bad["vox16"]["tick"] = json!(t + 1);
        assert_eq!(validate_player_state(&bad), Err(ValidationError("vox16_tick_ahead")));
    }

    #[allow(unused_mut)]
    #[test]
    fn rejects_huge_strings_arrays_deep_json_and_tick_caps() {
        // Field-level string cap (<= generic cap) and generic string cap.
        let medium = "x".repeat(65);
        let mut v = sample();
        v["gamemode"] = json!(medium);
        assert_eq!(validate_player_state(&v), Err(ValidationError("bad_string_field")));
        let big = "x".repeat(MAX_STRING_BYTES + 1);
        let mut v = sample();
        v["extra"] = json!(big);
        assert_eq!(validate_player_state(&v), Err(ValidationError("string_too_long")));

        // Array cap via an unknown top-level field.
        let mut v = sample();
        v["extra"] = json!(vec![0u8; MAX_ARRAY_LEN + 1]);
        assert_eq!(validate_player_state(&v), Err(ValidationError("array_too_long")));

        // Deeply nested JSON inside an otherwise valid object.
        let mut deep = json!(1);
        for _ in 0..(MAX_DEPTH + 2) {
            deep = json!([deep]);
        }
        let mut v = sample();
        v["extra"] = deep;
        assert_eq!(validate_player_state(&v), Err(ValidationError("json_too_deep")));

        // Deep nesting rejected even before our depth check by serde's parse limit.
        let mut text = String::from("[");
        for _ in 0..200 {
            text.push('[');
        }
        for _ in 0..201 {
            text.push(']');
        }
        assert!(validate_player_state_str(&text).is_err());
    }

    #[test]
    fn rejects_bad_stacks_inventory_and_wield() {
        let mut v = sample();
        v["inventory_v2"]["main"]["items"][0] = json!({"name": 5, "count": 1, "wear": 0});
        assert_eq!(validate_player_state(&v), Err(ValidationError("bad_stack")));

        let mut v = sample();
        v["inventory_v2"]["main"]["size"] = json!(35);
        assert_eq!(validate_player_state(&v), Err(ValidationError("slot_size_mismatch")));

        let mut v = sample();
        v["wielded"] = json!({"name": "x".repeat(300), "count": 1, "wear": 0});
        assert!(validate_player_state(&v).is_err());

        let mut v = sample();
        v["hotbar9"] = json!([1, 2, 3]);
        assert!(validate_player_state(&v).is_err());
    }

    #[test]
    fn accepts_minimal_disconnected_state_and_generated_one() {
        let minimal = r#"{"schema":2,"obs_version":2,"mode":"player","player_connected":false,"tick":9}"#;
        validate_player_state_str(minimal).unwrap();
        let generated = disconnected_state_json("bot", 42);
        validate_player_state_str(std::str::from_utf8(&generated).unwrap()).unwrap();
        let v: Value = serde_json::from_slice(&generated).unwrap();
        assert_eq!(v["player_connected"], json!(false));
        assert_eq!(v["tick"], json!(42));
        // No transport fields.
        for forbidden in ["relay", "token", "stream_id", "session_id", "seq", "Authorization"] {
            assert!(v.get(forbidden).is_none(), "must not contain {forbidden}");
        }
    }

    #[test]
    fn disconnected_generated_state_sanitizes_name() {
        let bytes = disconnected_state_json("bad\nname\u{0007}", 7);
        validate_player_state_str(std::str::from_utf8(&bytes).unwrap()).unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["player_name"], json!("badname"));

        // Non-ASCII names must be truncated by bytes (not chars) so the
        // generated document still passes the 64-byte player_name cap.
        let long = "é".repeat(64);
        let bytes = disconnected_state_json(&long, 8);
        validate_player_state_str(std::str::from_utf8(&bytes).unwrap()).unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        let name = v["player_name"].as_str().unwrap();
        assert!(name.len() <= 64 && name.len() == 64);
        assert_eq!(name.chars().count(), 32);
    }
}
