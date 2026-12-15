//! Semantic 48x27 `rle2_v1` view decoding and deterministic preview colours.
//!
//! Wire contract (from `experiments/agent/docs/game-tokens.md` and
//! `player.rs::View::decode`):
//! - `id_runs` / `dist_runs` are `[count, value, ...]`, non-negative, and both
//!   sum to `cells` (1296 for 48x27).
//! - Cell code `0` is a miss, `1..=25` is block palette id `code-1`, `26..` is
//!   entity index `code-26` into `view.entities`.
//! - Distances are quarter blocks; `range` is 64 blocks and `256` is the miss
//!   distance.
//! - `center` is 1-based and must be `[(48-1)/2+1, (27-1)/2+1] == [24, 14]`.
//!
//! The preview is a **coarse semantic block view, not a screenshot**.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const VIEW_W: usize = 48;
pub const VIEW_H: usize = 27;
pub const VIEW_CELLS: usize = VIEW_W * VIEW_H; // 1296
/// 1-based crosshair centre required by the tokenizer for a 48x27 render.
pub const VIEW_CENTER: [usize; 2] = [24, 14];
/// 0-based crosshair cell (left of the two middle columns).
pub const CROSSHAIR_XY: (usize, usize) = ((VIEW_W - 1) / 2, (VIEW_H - 1) / 2);
pub const RLE_ENCODING: &str = "rle2_v1";
pub const BLOCK_PALETTE_IDS: usize = 25;
pub const ENTITY_CODE_BASE: u16 = 26;
pub const MAX_VIEW_RANGE: f64 = 512.0;
pub const MAX_VIEW_ENTITIES: usize = 256;
/// 64 blocks * 4 quarter-blocks.
pub const MISS_DIST_Q: u16 = 256;

pub const MISS_RGB: [u8; 3] = [13, 15, 21];

/// 25 distinct muted colours for block palette ids 0..24 (wire codes 1..=25).
pub const BLOCK_PALETTE: [[u8; 3]; BLOCK_PALETTE_IDS] = [
    [128, 130, 134], // 0 stone
    [74, 78, 86],    // 1 deepslate
    [121, 92, 66],   // 2 dirt
    [96, 128, 78],   // 3 grass
    [196, 180, 132], // 4 sand
    [140, 134, 124], // 5 gravel
    [94, 74, 54],    // 6 log
    [168, 140, 96],  // 7 planks
    [66, 104, 70],   // 8 leaves
    [64, 98, 140],   // 9 water
    [176, 86, 52],   // 10 lava
    [142, 176, 196], // 11 ice
    [214, 220, 224], // 12 snow
    [58, 60, 66],    // 13 coal-ish dark block
    [186, 158, 132], // 14 iron-ish
    [196, 166, 82],  // 15 gold-ish
    [170, 92, 96],   // 16 flower / red plant
    [92, 134, 98],   // 17 cactus
    [166, 116, 102], // 18 mushroom
    [160, 196, 204], // 19 glass
    [154, 96, 84],   // 20 brick
    [128, 72, 74],   // 21 netherrack
    [196, 196, 146], // 22 end stone
    [86, 140, 140],  // 23 aquatic
    [150, 126, 176], // 24 misc / other
];

/// Bright highlight colours for entities (wire code 26+), cycled by index.
pub const ENTITY_PALETTE: [[u8; 3]; 6] = [
    [255, 110, 84],
    [255, 178, 64],
    [255, 96, 196],
    [112, 232, 168],
    [104, 196, 255],
    [240, 236, 120],
];

/// Decoded wire frame: 1296 cell codes and 1296 quantized distances.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedView {
    pub tick: u64,
    pub codes: Vec<u16>,
    pub dists_q: Vec<u16>,
    pub entities: Vec<String>,
    pub max_q: i64,
}

/// Decode and validate a strict 48x27 `rle2_v1` view object.
///
/// Error strings are bounded and never echo large payloads.
pub fn decode_view_rle(view: &Value) -> Result<DecodedView, String> {
    let obj = view
        .as_object()
        .ok_or_else(|| "view is not a JSON object".to_string())?;

    let tick = match obj.get("tick") {
        None | Some(Value::Null) => 0,
        Some(v) => v
            .as_u64()
            .ok_or_else(|| "view tick is not an unsigned integer".to_string())?,
    };
    let encoding = obj
        .get("encoding")
        .and_then(Value::as_str)
        .ok_or_else(|| "view encoding is missing".to_string())?;
    if encoding != RLE_ENCODING {
        return Err(format!("view encoding {encoding:?} is not {RLE_ENCODING}"));
    }
    let cells = obj
        .get("cells")
        .and_then(Value::as_u64)
        .ok_or_else(|| "view cells is missing".to_string())?;
    let dim = obj
        .get("dim")
        .and_then(Value::as_array)
        .ok_or_else(|| "view dim is missing".to_string())?;
    let dims: Vec<u64> = dim.iter().filter_map(Value::as_u64).collect();
    if dim.len() != 2 || dims.len() != 2 {
        return Err("view dim is not a pair of unsigned integers".to_string());
    }
    if dims != [VIEW_W as u64, VIEW_H as u64] {
        return Err(format!(
            "view dim {}x{} (want {VIEW_W}x{VIEW_H})",
            dims[0], dims[1]
        ));
    }
    if cells != VIEW_CELLS as u64 {
        return Err(format!("view cells {cells} (want {VIEW_CELLS})"));
    }
    let center = obj
        .get("center")
        .and_then(Value::as_array)
        .ok_or_else(|| "view center is missing".to_string())?;
    let centers: Vec<u64> = center.iter().filter_map(Value::as_u64).collect();
    if center.len() != 2 || centers.len() != 2 {
        return Err("view center is not a pair of unsigned integers".to_string());
    }
    if centers != [VIEW_CENTER[0] as u64, VIEW_CENTER[1] as u64] {
        return Err(format!(
            "view center {:?} (want {:?})",
            centers, VIEW_CENTER
        ));
    }
    let range = obj
        .get("range")
        .and_then(Value::as_f64)
        .ok_or_else(|| "view range is missing".to_string())?;
    if !(range.is_finite() && range > 0.0 && range <= MAX_VIEW_RANGE) {
        return Err(format!("view range {range} is outside 0..={MAX_VIEW_RANGE}"));
    }
    let max_q = (range * 4.0).round() as i64;
    if max_q <= 0 {
        return Err("view range rounds to zero reach".to_string());
    }

    // Lua's JSON writer omits (or nulls) an empty entity table, so a frame
    // with no entities legitimately has no `entities` key. The trainer's
    // `View.entities` defaults the same way.
    let mut entities = Vec::new();
    match obj.get("entities") {
        None | Some(Value::Null) => {}
        Some(entities_val) => {
            let entities_arr = entities_val
                .as_array()
                .ok_or_else(|| "view entities is not an array".to_string())?;
            if entities_arr.len() > MAX_VIEW_ENTITIES {
                return Err(format!(
                    "view has {} entities (cap {MAX_VIEW_ENTITIES})",
                    entities_arr.len()
                ));
            }
            entities.reserve(entities_arr.len());
            for (i, e) in entities_arr.iter().enumerate() {
                let eo = e
                    .as_object()
                    .ok_or_else(|| format!("view entity {i} is not an object"))?;
                let name = match eo.get("name") {
                    None | Some(Value::Null) => String::new(),
                    Some(v) => v
                        .as_str()
                        .ok_or_else(|| format!("view entity {i} name is not a string"))?
                        .to_string(),
                };
                entities.push(name);
            }
        }
    }

    let id_runs = decode_runs(obj.get("id_runs"), VIEW_CELLS, "id")?;
    let dist_runs = decode_runs(obj.get("dist_runs"), VIEW_CELLS, "dist")?;

    let code_max = 25 + entities.len() as i64;
    let mut codes = Vec::with_capacity(VIEW_CELLS);
    for &c in &id_runs {
        if c > code_max {
            return Err(format!(
                "view cell code {c} has no entity slot (max {code_max})"
            ));
        }
        codes.push(c as u16);
    }
    let mut dists_q = Vec::with_capacity(VIEW_CELLS);
    for &q in &dist_runs {
        if q > max_q {
            return Err(format!("view distance {q} exceeds range {range}"));
        }
        dists_q.push(q as u16);
    }
    Ok(DecodedView {
        tick,
        codes,
        dists_q,
        entities,
        max_q,
    })
}

fn decode_runs(value: Option<&Value>, cells: usize, what: &str) -> Result<Vec<i64>, String> {
    let arr = value
        .and_then(Value::as_array)
        .ok_or_else(|| format!("view {what}_runs is missing or not an array"))?;
    if arr.len() % 2 != 0 {
        return Err(format!(
            "view {what}_runs length {} is odd (want count,value pairs)",
            arr.len()
        ));
    }
    let mut out = Vec::with_capacity(cells);
    for (pair_idx, pair) in arr.chunks_exact(2).enumerate() {
        let count = pair[0]
            .as_i64()
            .ok_or_else(|| format!("view {what}_runs pair {pair_idx} count is not an integer"))?;
        let val = pair[1]
            .as_i64()
            .ok_or_else(|| format!("view {what}_runs pair {pair_idx} value is not an integer"))?;
        if count < 0 {
            return Err(format!("view {what}_runs negative count {count}"));
        }
        if val < 0 {
            return Err(format!("view {what}_runs negative value {val}"));
        }
        let count = count as usize;
        if count > cells - out.len() {
            return Err(format!("view {what}_runs overruns {cells} cells"));
        }
        out.resize(out.len() + count, val);
    }
    if out.len() != cells {
        return Err(format!("view {what}_runs sum {} != {cells}", out.len()));
    }
    Ok(out)
}

/// Run-length encode one stream as `[count, value, ...]` (empty input -> empty).
pub fn rle_encode(values: &[u16]) -> Vec<i64> {
    let mut runs = Vec::new();
    let mut iter = values.iter().copied().peekable();
    while let Some(v) = iter.next() {
        let mut count = 1i64;
        while iter.peek() == Some(&v) {
            iter.next();
            count += 1;
        }
        runs.push(count);
        runs.push(v as i64);
    }
    runs
}

/// Deterministic RGB for one cell: block palette + distance shading, bright
/// entity highlight, or near-black for a miss.
pub fn cell_rgb(code: u16, dist_q: u16) -> [u8; 3] {
    let t = (dist_q as f32 / MISS_DIST_Q as f32).clamp(0.0, 1.0);
    if code == 0 {
        return MISS_RGB;
    }
    if (code as usize) <= BLOCK_PALETTE_IDS {
        let base = BLOCK_PALETTE[code as usize - 1];
        let shade = 1.0 - 0.72 * t;
        return [
            (base[0] as f32 * shade).round() as u8,
            (base[1] as f32 * shade).round() as u8,
            (base[2] as f32 * shade).round() as u8,
        ];
    }
    let idx = (code - ENTITY_CODE_BASE) as usize;
    let base = ENTITY_PALETTE[idx % ENTITY_PALETTE.len()];
    let shade = 1.0 - 0.35 * t;
    [
        (base[0] as f32 * shade).round() as u8,
        (base[1] as f32 * shade).round() as u8,
        (base[2] as f32 * shade).round() as u8,
    ]
}

/// Small JSON summary of a preview frame embedded in scan reports.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreviewFrameInfo {
    pub tick: u64,
    pub view_tick: Option<u64>,
    pub palette_ids: Vec<u8>,
    pub entity_cells: u64,
    pub entity_count: usize,
}

/// One decoded eye frame kept for the GUI preview.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewFrame {
    pub tick: u64,
    pub view_tick: Option<u64>,
    pub codes: Vec<u16>,
    pub dists_q: Vec<u16>,
    pub entities: Vec<String>,
}

impl PreviewFrame {
    pub fn from_decoded(decoded: DecodedView, row_tick: u64, row_view_tick: Option<u64>) -> Self {
        Self {
            tick: row_tick,
            view_tick: row_view_tick,
            codes: decoded.codes,
            dists_q: decoded.dists_q,
            entities: decoded.entities,
        }
    }

    pub fn rgb_at(&self, x: usize, y: usize) -> [u8; 3] {
        let i = y * VIEW_W + x;
        cell_rgb(self.codes[i], self.dists_q[i])
    }

    /// Distinct block palette ids (0..24) visible in this frame.
    pub fn palette_ids(&self) -> Vec<u8> {
        let mut seen = [false; BLOCK_PALETTE_IDS];
        for &c in &self.codes {
            if c >= 1 && (c as usize) <= BLOCK_PALETTE_IDS {
                seen[c as usize - 1] = true;
            }
        }
        seen.iter()
            .enumerate()
            .filter_map(|(i, &on)| if on { Some(i as u8) } else { None })
            .collect()
    }

    pub fn entity_cells(&self) -> u64 {
        self.codes
            .iter()
            .filter(|&&c| c >= ENTITY_CODE_BASE)
            .count() as u64
    }

    pub fn info(&self) -> PreviewFrameInfo {
        PreviewFrameInfo {
            tick: self.tick,
            view_tick: self.view_tick,
            palette_ids: self.palette_ids(),
            entity_cells: self.entity_cells(),
            entity_count: self.entities.len(),
        }
    }

    /// Human label for a cell, used for hover / legend text.
    pub fn cell_label(&self, x: usize, y: usize) -> String {
        let i = y * VIEW_W + x;
        match self.codes[i] {
            0 => "miss".to_string(),
            c if (c as usize) <= BLOCK_PALETTE_IDS => format!(
                "block palette {} at {:.2} blocks",
                c - 1,
                self.dists_q[i] as f32 / 4.0
            ),
            c => {
                let idx = (c - ENTITY_CODE_BASE) as usize;
                let name = self
                    .entities
                    .get(idx)
                    .map(String::as_str)
                    .unwrap_or("unknown");
                format!("entity {name} at {:.2} blocks", self.dists_q[i] as f32 / 4.0)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn test_view_object(codes: &[u16], dists: &[u16], entities: Value) -> Value {
        json!({
            "tick": 17,
            "encoding": "rle2_v1",
            "cells": 1296,
            "dim": [48, 27],
            "fov": [120.0, 90.0],
            "range": 64.0,
            "center": [24, 14],
            "id_runs": rle_encode(codes),
            "dist_runs": rle_encode(dists),
            "entities": entities,
            "ms": 0.4
        })
    }

    fn grid() -> (Vec<u16>, Vec<u16>) {
        let mut codes = vec![0u16; VIEW_CELLS];
        let mut dists = vec![MISS_DIST_Q; VIEW_CELLS];
        for y in 13..27 {
            for x in 0..48 {
                let i = y * 48 + x;
                codes[i] = ((x + y) % 25 + 1) as u16;
                dists[i] = (i % 257) as u16;
            }
        }
        codes[13 * 48 + 23] = 26; // entity at crosshair
        dists[13 * 48 + 23] = 12;
        (codes, dists)
    }

    #[test]
    fn rle_roundtrip_and_validation() {
        let (codes, dists) = grid();
        let obj = test_view_object(&codes, &dists, json!([{"name": "player"}]));
        let d = decode_view_rle(&obj).unwrap();
        assert_eq!(d.codes, codes);
        assert_eq!(d.dists_q, dists);
        assert_eq!(d.entities, vec!["player".to_string()]);
        assert_eq!(d.max_q, 256);
        assert_eq!(d.tick, 17);
        assert_eq!(d.codes.len(), VIEW_CELLS);
    }

    #[test]
    fn missing_or_null_entities_decode_as_empty_table() {
        let (mut codes, dists) = grid();
        codes[13 * 48 + 23] = 25; // no entity cells
        let mut obj = test_view_object(&codes, &dists, json!([]));
        obj.as_object_mut().unwrap().remove("entities");
        let d = decode_view_rle(&obj).unwrap();
        assert!(d.entities.is_empty());
        assert_eq!(d.codes, codes);
        obj["entities"] = Value::Null;
        assert!(decode_view_rle(&obj).unwrap().entities.is_empty());
        // An entity cell still needs a real entity entry.
        obj["id_runs"] = json!([1296, 26]);
        assert!(decode_view_rle(&obj).unwrap_err().contains("entity slot"));
    }

    #[test]
    fn rle_rejects_bad_sums_bounds_and_shape() {
        let (codes, dists) = grid();
        let good = test_view_object(&codes, &dists, json!([{"name": "player"}]));

        let mut odd = good.clone();
        odd["id_runs"].as_array_mut().unwrap().pop();
        assert!(decode_view_rle(&odd).unwrap_err().contains("odd"));

        let mut over = good.clone();
        over["dist_runs"][0] = json!(1297);
        assert!(decode_view_rle(&over).unwrap_err().contains("overruns"));

        let mut under = good.clone();
        under["id_runs"] = json!([100, 1, 100, 2]);
        assert!(decode_view_rle(&under).unwrap_err().contains("sum"));

        let mut neg = good.clone();
        neg["id_runs"][0] = json!(-1);
        assert!(decode_view_rle(&neg).unwrap_err().contains("negative"));

        let mut bad_code = good.clone();
        bad_code["id_runs"] = json!([1296, 27]); // entity code with empty/short table
        assert!(decode_view_rle(&bad_code).unwrap_err().contains("entity slot"));
        bad_code["entities"] = json!([{"name": "mobs:cow"}]);
        bad_code["id_runs"] = json!([1296, 26]);
        assert!(decode_view_rle(&bad_code).is_ok());

        let mut bad_dist = good.clone();
        bad_dist["dist_runs"] = json!([1296, 257]);
        assert!(decode_view_rle(&bad_dist).unwrap_err().contains("exceeds range"));

        let mut bad_center = good.clone();
        bad_center["center"] = json!([25, 14]);
        assert!(decode_view_rle(&bad_center).unwrap_err().contains("center"));

        let mut bad_dim = good.clone();
        bad_dim["dim"] = json!([32, 18]);
        assert!(decode_view_rle(&bad_dim).unwrap_err().contains("dim"));

        let mut bad_cells = good.clone();
        bad_cells["cells"] = json!(1000);
        assert!(decode_view_rle(&bad_cells).unwrap_err().contains("cells"));

        let mut bad_enc = good;
        bad_enc["encoding"] = json!("flat_v0");
        assert!(decode_view_rle(&bad_enc).unwrap_err().contains("encoding"));
    }

    #[test]
    fn palette_is_distinct_and_shading_darkens() {
        let mut seen = std::collections::BTreeSet::new();
        for c in &BLOCK_PALETTE {
            assert!(seen.insert(*c), "duplicate palette colour {c:?}");
            assert!(c.iter().all(|&v| v < 240), "palette should be muted");
        }
        assert_eq!(seen.len(), 25);
        assert_eq!(cell_rgb(0, 0), MISS_RGB);
        let near = cell_rgb(3, 0);
        let far = cell_rgb(3, 256);
        let sum = |c: [u8; 3]| c[0] as u32 + c[1] as u32 + c[2] as u32;
        assert!(sum(near) > sum(far));
        let ent = cell_rgb(26, 0);
        assert!(ent[0] > 200, "entity cells are highlighted: {ent:?}");
        assert!(BLOCK_PALETTE.iter().all(|b| b[0] < 220));
    }

    #[test]
    fn preview_frame_maps_cells_and_info() {
        let (codes, dists) = grid();
        let obj = test_view_object(&codes, &dists, json!([{"name": "mobs:cow"}]));
        let decoded = decode_view_rle(&obj).unwrap();
        let frame = PreviewFrame::from_decoded(decoded, 9, Some(17));
        assert_eq!(frame.codes.len(), 1296);
        assert_eq!(frame.rgb_at(23, 13), cell_rgb(26, 12));
        assert_eq!(frame.codes[13 * 48 + 23], 26);
        assert!(frame.cell_label(23, 13).contains("mobs:cow"));
        assert!(frame.cell_label(0, 0).contains("miss"));
        let info = frame.info();
        assert_eq!(info.tick, 9);
        assert_eq!(info.view_tick, Some(17));
        assert_eq!(info.entity_cells, 1);
        assert_eq!(info.entity_count, 1);
        assert!(info.palette_ids.contains(&0));
        assert_eq!(frame.palette_ids().len(), 25);
    }
}
