//! Action file parsing, control-state diffing and staleness tracking.
//!
//! The action file is a sequence of flat JSON objects, one per line. The last
//! valid line wins. Unknown fields are ignored so the brain can extend the
//! schema without breaking the injector.

use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// Currently open formspec, used to pick the slot-coordinate table for the
/// one-shot UI verbs. `None` means the world, not a formspec.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ui {
    #[default]
    None,
    Inventory,
    Craft,
    Chest,
    Furnace,
}

impl Ui {
    pub fn parse(text: &str) -> Option<Self> {
        let eq = |want: &str| text.eq_ignore_ascii_case(want);
        if eq("none") {
            Some(Self::None)
        } else if eq("inventory") {
            Some(Self::Inventory)
        } else if eq("craft") || eq("crafting") || eq("crafting_table") || eq("table") {
            Some(Self::Craft)
        } else if eq("chest") {
            Some(Self::Chest)
        } else if eq("furnace") {
            Some(Self::Furnace)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Inventory => "inventory",
            Self::Craft => "craft",
            Self::Chest => "chest",
            Self::Furnace => "furnace",
        }
    }

    /// Number of addressable slots in the UI's `click`/`drag` table.
    pub fn slot_count(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Inventory | Self::Craft => 46,
            Self::Chest => 63,
            Self::Furnace => 39,
        }
    }

    /// The result/output slot used by `take` (shift-click to quick-move).
    pub fn output_slot(self) -> Option<u8> {
        match self {
            Self::Inventory | Self::Craft => Some(10),
            Self::Furnace => Some(3),
            Self::Chest | Self::None => None,
        }
    }
}

/// One action chunk. Movement fields are 0..1; a key is held when the value is
/// at least 0.5. `slot` is 1..9, or 0 when the line does not select a slot.
///
/// UI fields are optional and default to "do nothing", so action lines written
/// for the original movement-only schema remain valid. `click`, `from_slot`,
/// `to_slot` and `recipe` are 1-based; 0 means "not set".
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Action {
    pub seq: i64,
    pub forward: f32,
    pub back: f32,
    pub left: f32,
    pub right: f32,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
    pub dig: bool,
    pub place: bool,
    pub slot: u8,
    pub dyaw: f32,
    pub dpitch: f32,
    pub ui: Ui,
    pub click: u8,
    /// `click_button: "right"`; false means left.
    pub click_right: bool,
    /// Hold Shift (sneak key) while clicking.
    pub click_shift: bool,
    pub drag: bool,
    pub from_slot: u8,
    pub to_slot: u8,
    /// 1-based item cell on page 1 of the recipe book.
    pub recipe: u8,
    /// Shift-click the current UI's output slot.
    pub take: bool,
}

/// Digital key/button state derived from an `Action`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyState {
    pub forward: bool,
    pub back: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub sneak: bool,
    pub sprint: bool,
    pub dig: bool,
    pub place: bool,
    /// Selected hotbar slot, 0 when unknown.
    pub slot: u8,
}

impl KeyState {
    pub fn from_action(a: &Action) -> Self {
        Self {
            forward: a.forward >= 0.5,
            back: a.back >= 0.5,
            left: a.left >= 0.5,
            right: a.right >= 0.5,
            jump: a.jump,
            sneak: a.sneak,
            sprint: a.sprint,
            dig: a.dig,
            place: a.place,
            slot: a.slot,
        }
    }

    /// Build the desired state, keeping the previously selected slot when the
    /// new action line omits it (`slot` = 0).
    pub fn from_action_keep_slot(a: &Action, current_slot: u8) -> Self {
        let mut s = Self::from_action(a);
        if s.slot == 0 {
            s.slot = current_slot;
        }
        s
    }

    /// All movement/button controls released, selection unchanged.
    pub fn controls_released(slot: u8) -> Self {
        Self {
            slot,
            ..Self::default()
        }
    }

}

/// Virtual keys understood by the injector. Slots are 1-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Forward,
    Back,
    Left,
    Right,
    Jump,
    Sneak,
    Sprint,
    Dig,
    Place,
    Slot(u8),
    Inventory,
}

impl Key {
    pub fn label(self) -> String {
        match self {
            Key::Forward => "forward".into(),
            Key::Back => "back".into(),
            Key::Left => "left".into(),
            Key::Right => "right".into(),
            Key::Jump => "jump".into(),
            Key::Sneak => "sneak".into(),
            Key::Sprint => "sprint".into(),
            Key::Dig => "dig".into(),
            Key::Place => "place".into(),
            Key::Slot(n) => format!("slot{n}"),
            Key::Inventory => "inventory".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub down: bool,
}

/// Luanti/Luanti-client virtual-key codes. These are Windows VK codes; the
/// injector also writes the corresponding scancode into the message lParam.
///
/// Source: `experiments/game/tools/luanti-src/luanti-5.18.1/src/defaultsettings.cpp`
/// - keymap_forward  SYSTEM_SCANCODE_26 = W
/// - keymap_backward SYSTEM_SCANCODE_22 = S
/// - keymap_left     SYSTEM_SCANCODE_4  = A
/// - keymap_right    SYSTEM_SCANCODE_7  = D
/// - keymap_jump     SYSTEM_SCANCODE_44 = Space
/// - keymap_sneak    SYSTEM_SCANCODE_225= LShift
/// - keymap_aux1     SYSTEM_SCANCODE_8  = E   (Mineclonia sprint = aux1+forward)
/// - keymap_slot1..9 SYSTEM_SCANCODE_30..38 = 1..9
#[derive(Clone, Copy, Debug)]
pub struct KeyMap {
    pub forward: u32,
    pub back: u32,
    pub left: u32,
    pub right: u32,
    pub jump: u32,
    pub sneak: u32,
    /// Mineclonia's sprint is `aux1` + forward. aux1 defaults to E.
    pub sprint: u32,
    pub slot_base: u32,
    /// keymap_inventory defaults to I (SYSTEM_SCANCODE_12).
    pub inventory: u32,
}

impl Default for KeyMap {
    fn default() -> Self {
        Self {
            forward: 0x57, // W
            back: 0x53,    // S
            left: 0x41,    // A
            right: 0x44,   // D
            jump: 0x20,    // Space
            sneak: 0x10,   // LShift
            sprint: 0x45,  // E = keymap_aux1
            slot_base: 0x31, // '1'
            inventory: 0x49, // I = keymap_inventory
        }
    }
}

impl KeyMap {
    pub fn vk(&self, key: Key) -> u32 {
        match key {
            Key::Forward => self.forward,
            Key::Back => self.back,
            Key::Left => self.left,
            Key::Right => self.right,
            Key::Jump => self.jump,
            Key::Sneak => self.sneak,
            Key::Sprint => self.sprint,
            Key::Dig | Key::Place => 0, // mouse, handled by the caller
            Key::Slot(n) => self.slot_base + (n.saturating_sub(1) as u32),
            Key::Inventory => self.inventory,
        }
    }
}

/// Produce only the transitions between two states. Releases come first so a
/// direction change does not leave opposing keys down.
pub fn diff(prev: KeyState, next: KeyState) -> Vec<KeyEvent> {
    let mut out = Vec::new();

    macro_rules! one {
        ($field:ident, $key:expr) => {
            if prev.$field && !next.$field {
                out.push(KeyEvent { key: $key, down: false });
            }
        };
    }
    one!(forward, Key::Forward);
    one!(back, Key::Back);
    one!(left, Key::Left);
    one!(right, Key::Right);
    one!(jump, Key::Jump);
    one!(sneak, Key::Sneak);
    one!(sprint, Key::Sprint);
    one!(dig, Key::Dig);
    one!(place, Key::Place);

    macro_rules! one_down {
        ($field:ident, $key:expr) => {
            if !prev.$field && next.$field {
                out.push(KeyEvent { key: $key, down: true });
            }
        };
    }
    one_down!(forward, Key::Forward);
    one_down!(back, Key::Back);
    one_down!(left, Key::Left);
    one_down!(right, Key::Right);
    one_down!(jump, Key::Jump);
    one_down!(sneak, Key::Sneak);
    one_down!(sprint, Key::Sprint);
    one_down!(dig, Key::Dig);
    one_down!(place, Key::Place);

    // Slot keys are taps, not holds. Emit a single down for a new selection;
    // the injector immediately follows it with an up.
    if next.slot != 0 && next.slot != prev.slot {
        out.push(KeyEvent {
            key: Key::Slot(next.slot),
            down: true,
        });
    }
    out
}

/// Tracks the age of the newest action-file write.
#[derive(Clone, Debug)]
pub struct StaleTracker {
    timeout: Duration,
    last_fresh: Instant,
}

impl StaleTracker {
    pub fn new(timeout_ms: u64, now: Instant) -> Self {
        Self {
            timeout: Duration::from_millis(timeout_ms),
            last_fresh: now,
        }
    }

    pub fn mark_fresh(&mut self, now: Instant) {
        self.last_fresh = now;
    }

    pub fn is_stale(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_fresh) > self.timeout
    }

}

/// Parsed snapshot of the action file.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub action: Option<Action>,
    pub line_hash: Option<u64>,
    pub mtime: Option<SystemTime>,
    pub file_hash: u64,
    pub parse_errors: usize,
}

fn trim_line_bytes(mut b: &[u8]) -> &[u8] {
    const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
    loop {
        if let Some((&c, rest)) = b.split_first() {
            if c.is_ascii_whitespace() {
                b = rest;
                continue;
            }
        }
        if b.starts_with(BOM) {
            b = &b[BOM.len()..];
            continue;
        }
        break;
    }
    loop {
        if let Some((&c, rest)) = b.split_last() {
            if c.is_ascii_whitespace() {
                b = rest;
                continue;
            }
        }
        if b.ends_with(BOM) {
            b = &b[..b.len() - BOM.len()];
            continue;
        }
        break;
    }
    b
}

/// Parse the last valid line of a byte buffer. Returns the action, the FNV-1a
/// hash of the line that produced it, and the number of non-empty lines that
/// failed to parse.
pub fn parse_latest(bytes: &[u8]) -> (Option<Action>, Option<u64>, usize) {
    let mut action = None;
    let mut hash = None;
    let mut errors = 0usize;
    for raw in bytes.split(|&b| b == b'\n') {
        let trimmed = trim_line_bytes(raw);
        if trimmed.is_empty() {
            continue;
        }
        let lossy;
        let valid = match std::str::from_utf8(trimmed) {
            Ok(s) => s,
            Err(_) => {
                lossy = String::from_utf8_lossy(trimmed);
                lossy.as_ref()
            }
        };
        let text = valid.trim_matches(|c: char| c == '\u{feff}' || c.is_whitespace());
        if text.is_empty() {
            continue;
        }
        match parse_action_text(text) {
            Ok(a) => {
                action = Some(a);
                hash = Some(fnv1a(text.as_bytes()));
            }
            Err(_) => errors += 1,
        }
    }
    (action, hash, errors)
}

/// Reusable snapshot reader. Reuses its byte buffer across polls so the hot
/// loop does not allocate a fresh `Vec` for every action-file read.
#[derive(Debug, Default)]
pub struct SnapshotReader {
    buf: Vec<u8>,
}

impl SnapshotReader {
    pub fn new() -> Self {
        Self {
            buf: Vec::with_capacity(4096),
        }
    }

    pub fn read(&mut self, path: &Path) -> io::Result<Snapshot> {
        let mut file = fs::File::open(path)?;
        let meta = file.metadata()?;
        let mtime = meta.modified().ok();
        self.buf.clear();
        let len = meta.len();
        if len > 0 && len <= usize::MAX as u64 {
            self.buf.reserve(len as usize);
        }
        file.read_to_end(&mut self.buf)?;
        let (action, line_hash, parse_errors) = parse_latest(&self.buf);
        Ok(Snapshot {
            action,
            line_hash,
            mtime,
            file_hash: fnv1a(&self.buf),
            parse_errors,
        })
    }
}

#[cfg(test)]
pub fn read_snapshot(path: &Path) -> io::Result<Snapshot> {
    SnapshotReader::new().read(path)
}

pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

#[cfg(test)]
pub fn parse_action_line(line: &str) -> Result<Action, String> {
    let text = line
        .trim_start_matches('\u{feff}')
        .trim_matches(|c: char| c.is_whitespace());
    if text.is_empty() {
        return Err("empty line".into());
    }
    parse_action_text(text)
}

fn parse_action_text(text: &str) -> Result<Action, String> {
    let mut p = JsonParser::new(text.as_bytes());
    p.skip_ws();
    p.expect(b'{')?;

    let mut action = Action::default();
    p.skip_ws();
    if p.peek() == Some(b'}') {
        p.pos += 1;
        p.skip_ws();
        if p.pos != p.len() {
            return Err("trailing data after object".into());
        }
        return Ok(action);
    }

    loop {
        p.skip_ws();
        let key = p.parse_string()?;
        p.skip_ws();
        p.expect(b':')?;
        p.skip_ws();

        match key.as_str() {
            "seq" => action.seq = p.parse_value()?.as_i64("seq")?,
            "forward" => action.forward = p.parse_value()?.as_unit("forward")?,
            "back" => action.back = p.parse_value()?.as_unit("back")?,
            "left" => action.left = p.parse_value()?.as_unit("left")?,
            "right" => action.right = p.parse_value()?.as_unit("right")?,
            "jump" => action.jump = p.parse_value()?.as_bool("jump")?,
            "sneak" => action.sneak = p.parse_value()?.as_bool("sneak")?,
            "sprint" => action.sprint = p.parse_value()?.as_bool("sprint")?,
            "dig" => action.dig = p.parse_value()?.as_bool("dig")?,
            "place" => action.place = p.parse_value()?.as_bool("place")?,
            "slot" => {
                let n = p.parse_value()?.as_i64("slot")?;
                if !(0..=9).contains(&n) {
                    return Err(format!("slot out of range 0..9 (got {n})"));
                }
                action.slot = n as u8;
            }
            "dyaw" => action.dyaw = p.parse_value()?.as_f32("dyaw")?,
            "dpitch" => action.dpitch = p.parse_value()?.as_f32("dpitch")?,
            "ui" => {
                let s = p.parse_value()?;
                let Value::Str(s) = s else {
                    return Err("ui: expected string".into());
                };
                action.ui = Ui::parse(&s)
                    .ok_or_else(|| format!("ui: unknown value '{s}'"))?;
            }
            "click" => action.click = parse_index(p.parse_value()?, "click")?,
            "click_button" => {
                let s = p.parse_value()?;
                let Value::Str(s) = s else {
                    return Err("click_button: expected \"left\" or \"right\"".into());
                };
                match s.to_ascii_lowercase().as_str() {
                    "left" => action.click_right = false,
                    "right" => action.click_right = true,
                    _ => {
                        return Err(format!(
                            "click_button: expected \"left\" or \"right\" (got '{s}')"
                        ))
                    }
                }
            }
            "click_shift" => action.click_shift = p.parse_value()?.as_bool("click_shift")?,
            "drag" => action.drag = p.parse_value()?.as_bool("drag")?,
            "from_slot" => action.from_slot = parse_index(p.parse_value()?, "from_slot")?,
            "to_slot" => action.to_slot = parse_index(p.parse_value()?, "to_slot")?,
            "recipe" => action.recipe = parse_index(p.parse_value()?, "recipe")?,
            "take" => action.take = p.parse_value()?.as_bool("take")?,
            _ => {
                // Skip any JSON value (including nested objects/arrays) so an
                // unknown extension field cannot desynchronise the scanner.
                p.skip_value(0)?;
            }
        }

        p.skip_ws();
        match p.peek() {
            Some(b',') => {
                p.pos += 1;
            }
            Some(b'}') => {
                p.pos += 1;
                break;
            }
            _ => return Err("expected ',' or '}'".into()),
        }
    }

    p.skip_ws();
    if p.pos != p.len() {
        return Err("trailing data after object".into());
    }

    if action.recipe > RECIPE_CELLS {
        return Err(format!(
            "recipe out of range 1..{RECIPE_CELLS} (got {})",
            action.recipe
        ));
    }
    if action.ui != Ui::None {
        let max = action.ui.slot_count();
        for (field, value) in [
            ("click", action.click),
            ("from_slot", action.from_slot),
            ("to_slot", action.to_slot),
        ] {
            if value > max {
                return Err(format!(
                    "{field} out of range 1..{max} for ui={} (got {value})",
                    action.ui.as_str()
                ));
            }
        }
    }
    Ok(action)
}

fn parse_index(v: Value, field: &str) -> Result<u8, String> {
    let n = v.as_i64(field)?;
    if !(0..=99).contains(&n) {
        return Err(format!("{field} out of range 0..99 (got {n})"));
    }
    Ok(n as u8)
}

// ---------------------------------------------------------------------------
// UI coordinate tables
//
// Luanti 5.18.1 real-coordinate formspecs (used by every Mineclonia UI here
// except the recipe book):
//   use_imgsize = min(576/inv_w, 432/inv_h)            [calculateImgsize]
//   imgsize     = trunc(use_imgsize)
//   spacing     = imgsize * 1.25 (lists, real coordinates)
//   size        = inv_w * imgsize x inv_h * imgsize, then v2s32 truncation
//   origin      = centered on the 640x480 client
//   element     = origin + trunc(formspec_pos * imgsize)
//   list slot i = element + trunc(i * spacing) + imgsize/2
// Real-coordinate elements are not offset by the legacy padding. The slot
// backgrounds are separate image elements at 1.25-unit positions, so their
// truncation jitter matches the list slots to within one pixel.
// This is exact for screen_w=640, screen_h=480, gui_scaling=1.0 (the config
// used by the live test). hud_scaling does not affect formspecs.
// ---------------------------------------------------------------------------

const SCREEN_W: i32 = 640;
const SCREEN_H: i32 = 480;
const IMGSIZE: i32 = 39;
const SLOT_PITCH: f32 = 48.75;

/// The recipe book's first page is a 10x5 grid of 1.1x1.1 item buttons.
pub const RECIPE_COLUMNS: u8 = 10;
pub const RECIPE_ROWS: u8 = 5;
pub const RECIPE_CELLS: u8 = RECIPE_COLUMNS * RECIPE_ROWS;

/// Top-left of the centered formspec in client pixels. The inventory tab is
/// taller than the three block UIs, so it sits 9 px higher.
fn ui_origin(ui: Ui) -> (i32, i32) {
    let height = match ui {
        Ui::Inventory => 10.9f32,
        Ui::Craft | Ui::Chest | Ui::Furnace => 10.425f32,
        Ui::None => 0.0,
    };
    let w = (11.75f32 * IMGSIZE as f32) as i32;
    let h = (height * IMGSIZE as f32) as i32;
    (SCREEN_W / 2 - w / 2, SCREEN_H / 2 - h / 2)
}

/// Absolute top-left of a real-coordinate element.
fn real_pos(ui: Ui, fx: f32, fy: f32) -> (i32, i32) {
    let (ox, oy) = ui_origin(ui);
    (
        ox + (fx * IMGSIZE as f32) as i32,
        oy + (fy * IMGSIZE as f32) as i32,
    )
}

/// Slot `col,row` of a list element whose top-left is `(lx,ly)`.
fn list_slot(ui: Ui, lx: f32, ly: f32, col: usize, row: usize) -> (i32, i32) {
    let (px, py) = real_pos(ui, lx, ly);
    (
        px + (col as f32 * SLOT_PITCH) as i32 + IMGSIZE / 2,
        py + (row as f32 * SLOT_PITCH) as i32 + IMGSIZE / 2,
    )
}

/// Centre of a real-coordinate image_button of `w,h` formspec units.
fn button_center(ui: Ui, fx: f32, fy: f32, w: f32, h: f32) -> (i32, i32) {
    let (px, py) = real_pos(ui, fx, fy);
    (
        px + (w * IMGSIZE as f32) as i32 / 2,
        py + (h * IMGSIZE as f32) as i32 / 2,
    )
}

fn legacy_axis(rect_origin: i32, padding: i32, spacing: f32, pos: f32, imgsize: i32,
               button_size: f32) -> (i32, i32) {
    let local = (padding as f32 + pos * spacing) as i32;
    let geom = (button_size * spacing - (spacing - imgsize as f32)) as i32;
    (rect_origin + local, geom)
}

/// Pixel centre of a 1-based slot in the named UI at 640x480, gui_scaling=1.
pub fn slot_center(ui: Ui, index: u8) -> Option<(i32, i32)> {
    if index == 0 || index > ui.slot_count() {
        return None;
    }
    if ui == Ui::None {
        return None;
    }

    // Special slots first. The numbers are the documented 1-based indices.
    match ui {
        Ui::Inventory => match index {
            1..=4 => {
                return Some(list_slot(
                    ui,
                    0.375,
                    0.375 + (index - 1) as f32 * 1.25,
                    0,
                    0,
                ));
            }
            5 => return Some(list_slot(ui, 5.375, 4.125, 0, 0)),
            6..=9 => {
                let k = index - 6;
                let ly = if k < 2 { 0.875 } else { 2.125 };
                return Some(list_slot(ui, 6.625, ly, (k % 2) as usize, 0));
            }
            10 => return Some(list_slot(ui, 10.375, 1.0, 0, 0)),
            _ => {}
        },
        Ui::Craft => match index {
            1..=9 => {
                let k = (index - 1) as usize;
                return Some(list_slot(ui, 2.25, 0.75, k % 3, k / 3));
            }
            10 => return Some(list_slot(ui, 8.2, 2.0, 0, 0)),
            _ => {}
        },
        Ui::Chest => {
            if index <= 27 {
                let k = (index - 1) as usize;
                return Some(list_slot(ui, 0.375, 0.75, k % 9, k / 9));
            }
        }
        Ui::Furnace => match index {
            1 => return Some(list_slot(ui, 3.5, 0.75, 0, 0)),
            2 => return Some(list_slot(ui, 3.5, 3.25, 0, 0)),
            3 => return Some(list_slot(ui, 7.875, 2.0, 0, 0)),
            _ => {}
        },
        Ui::None => {}
    }

    // Player main list 9x3 followed by the 9-cell hotbar. Every special slot
    // above is numbered before player_first.
    let (player_first, main_y, hotbar_y) = match ui {
        Ui::Inventory => (11u8, 5.575, 9.525),
        Ui::Craft => (11u8, 5.1, 9.05),
        Ui::Chest => (28u8, 5.1, 9.05),
        Ui::Furnace => (4u8, 5.1, 9.05),
        Ui::None => unreachable!(),
    };
    let k = index - player_first;
    if k < 27 {
        let (col, row) = ((k % 9) as usize, (k / 9) as usize);
        return Some(list_slot(ui, 0.375, main_y, col, row));
    }
    if k < 36 {
        let col = (k - 27) as usize;
        return Some(list_slot(ui, 0.375, hotbar_y, col, 0));
    }
    None
}

/// Human-readable slot label for logs. Not used for geometry.
pub fn slot_label(ui: Ui, index: u8) -> String {
    match (ui, index) {
        (Ui::Inventory, 1..=4) => format!("armor{index}"),
        (Ui::Inventory, 5) => "offhand".into(),
        (Ui::Inventory, 6..=9) => format!("craft{}", index - 5),
        (Ui::Inventory, 10) => "craftpreview".into(),
        (Ui::Craft, 1..=9) => format!("craftgrid{index}"),
        (Ui::Craft, 10) => "craftpreview".into(),
        (Ui::Chest, 1..=27) => format!("chest{index}"),
        (Ui::Furnace, 1) => "src".into(),
        (Ui::Furnace, 2) => "fuel".into(),
        (Ui::Furnace, 3) => "dst".into(),
        (_, 0) => "none".into(),
        _ => {
            let first = match ui {
                Ui::Inventory | Ui::Craft => 11,
                Ui::Chest => 28,
                Ui::Furnace => 4,
                Ui::None => 0,
            };
            if index >= first && index < first + 27 {
                format!("main{}", 10 + index - first)
            } else if index >= first + 27 {
                format!("hotbar{}", index - first - 27 + 1)
            } else {
                format!("slot{index}")
            }
        }
    }
}

/// Centre of the recipe-book button in the inventory, crafting-table or
/// furnace UI. Chests have no recipe book.
pub fn recipe_book_button(ui: Ui) -> Option<(i32, i32)> {
    match ui {
        // image_button[6.575,4.075;1.1,1.1]
        Ui::Inventory => Some(button_center(ui, 6.575, 4.075, 1.1, 1.1)),
        // image_button[0.325,1.95;1.1,1.1]
        Ui::Craft => Some(button_center(ui, 0.325, 1.95, 1.1, 1.1)),
        // image_button[7.85,0.6;1,1] with field `craftguide`
        Ui::Furnace => Some(button_center(ui, 7.85, 0.6, 1.0, 1.0)),
        Ui::Chest | Ui::None => None,
    }
}

/// Pixel centre of a 1-based item cell on page 1 of mcl_craftguide.
///
/// The recipe book does not send `formspec_version`, so Luanti uses legacy
/// coordinates. For size[9.65,9] at 640x480: imgsize 38, spacing 47.5127 x
/// 43.8578, padding 14, form rect 82,27. Item buttons are 1.1x1.1 at
/// (0.95*X, Y+1) with X in 0..9 and Y in 0..4.
pub fn recipe_cell_center(index: u8) -> Option<(i32, i32)> {
    if index == 0 || index > RECIPE_CELLS {
        return None;
    }
    let i = index - 1;
    let x = (i % RECIPE_COLUMNS) as f32;
    let y = (i / RECIPE_COLUMNS) as f32 + 1.0;
    let (left, w) = legacy_axis(82, 14, 47.5127, 0.95 * x, 38, 1.1);
    let (top, h) = legacy_axis(27, 14, 43.8578, y, 38, 1.1);
    Some((left + w / 2, top + h / 2))
}

/// Sanity check used by tests: every addressable UI centre is on-screen.
#[cfg(test)]
pub fn all_centers(ui: Ui) -> Vec<(u8, i32, i32)> {
    (1..=ui.slot_count())
        .filter_map(|i| slot_center(ui, i).map(|(x, y)| (i, x, y)))
        .collect()
}

#[cfg(test)]
pub fn screen_bounds() -> (i32, i32) {
    (SCREEN_W, SCREEN_H)
}

#[derive(Debug)]
enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
}

impl Value {
    fn as_bool(&self, field: &str) -> Result<bool, String> {
        match self {
            Value::Bool(b) => Ok(*b),
            Value::Number(n) => Ok(*n != 0.0),
            Value::Str(s) => match s.to_ascii_lowercase().as_str() {
                "true" | "1" => Ok(true),
                "false" | "0" => Ok(false),
                _ => Err(format!("{field}: expected bool")),
            },
            _ => Err(format!("{field}: expected bool")),
        }
    }

    fn as_f32(&self, field: &str) -> Result<f32, String> {
        match self {
            Value::Number(n) => {
                let f = *n as f32;
                if !f.is_finite() {
                    return Err(format!("{field}: number out of range"));
                }
                Ok(f)
            }
            Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            _ => Err(format!("{field}: expected number")),
        }
    }

    fn as_unit(&self, field: &str) -> Result<f32, String> {
        Ok(self.as_f32(field)?.clamp(0.0, 1.0))
    }

    fn as_i64(&self, field: &str) -> Result<i64, String> {
        match self {
            Value::Number(n) => {
                if !n.is_finite() {
                    return Err(format!("{field}: non-finite number"));
                }
                Ok(*n as i64)
            }
            _ => Err(format!("{field}: expected integer")),
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn len(&self) -> usize {
        self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            match b {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn expect(&mut self, want: u8) -> Result<(), String> {
        match self.peek() {
            Some(b) if b == want => {
                self.pos += 1;
                Ok(())
            }
            Some(b) => Err(format!(
                "expected '{}' at byte {}, found '{}'",
                want as char, self.pos, b as char
            )),
            None => Err(format!("expected '{}' at end of line", want as char)),
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let b = self
                .peek()
                .ok_or_else(|| "unterminated string".to_string())?;
            match b {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let esc = self
                        .peek()
                        .ok_or_else(|| "unterminated escape".to_string())?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.parse_hex4()?;
                            let code = if (0xD800..=0xDBFF).contains(&hi) {
                                self.expect(b'\\')?;
                                self.expect(b'u')?;
                                let lo = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&lo) {
                                    return Err("invalid low surrogate".into());
                                }
                                0x10000u32 + (((hi as u32) - 0xD800) << 10)
                                    + ((lo as u32) - 0xDC00)
                            } else if (0xDC00..=0xDFFF).contains(&hi) {
                                return Err("unexpected low surrogate".into());
                            } else {
                                hi as u32
                            };
                            let ch = char::from_u32(code)
                                .ok_or_else(|| "invalid unicode escape".to_string())?;
                            out.push(ch);
                        }
                        _ => return Err(format!("unsupported escape \\{}", esc as char)),
                    }
                }
                0x00..=0x1f => return Err("control character in string".into()),
                b if b < 0x80 => {
                    out.push(b as char);
                    self.pos += 1;
                }
                _ => {
                    // The input is a &str, so one UTF-8 character is always
                    // valid; decode only its bytes instead of revalidating the
                    // entire remaining suffix on every character.
                    let len = match b {
                        0xC0..=0xDF => 2,
                        0xE0..=0xEF => 3,
                        0xF0..=0xF7 => 4,
                        _ => return Err("invalid utf-8".into()),
                    };
                    let end = self.pos + len;
                    let s = self
                        .bytes
                        .get(self.pos..end)
                        .and_then(|bytes| std::str::from_utf8(bytes).ok())
                        .ok_or_else(|| "invalid utf-8".to_string())?;
                    out.push_str(s);
                    self.pos = end;
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let mut v = 0u16;
        for _ in 0..4 {
            let b = self
                .peek()
                .ok_or_else(|| "short unicode escape".to_string())?;
            self.pos += 1;
            let d = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return Err("invalid unicode escape".into()),
            };
            v = (v << 4) | d as u16;
        }
        Ok(v)
    }

    fn parse_value(&mut self) -> Result<Value, String> {
        match self.peek() {
            Some(b'"') => Ok(Value::Str(self.parse_string()?)),
            Some(b't') => {
                self.expect_literal(b"true")?;
                Ok(Value::Bool(true))
            }
            Some(b'f') => {
                self.expect_literal(b"false")?;
                Ok(Value::Bool(false))
            }
            Some(b'n') => {
                self.expect_literal(b"null")?;
                Ok(Value::Null)
            }
            Some(b'-') | Some(b'0'..=b'9') => Ok(Value::Number(self.parse_number()?)),
            Some(b'{') | Some(b'[') => {
                Err("nested objects/arrays are not supported in action lines".into())
            }
            Some(b) => Err(format!("unexpected byte '{}'", b as char)),
            None => Err("unexpected end of line".into()),
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!(
                "expected literal '{}'",
                String::from_utf8_lossy(lit)
            ))
        }
    }

    /// Skip a string without allocating. Used for unknown fields and nested
    /// extension values that the injector does not interpret.
    fn skip_string(&mut self) -> Result<(), String> {
        self.expect(b'"')?;
        loop {
            let b = self
                .peek()
                .ok_or_else(|| "unterminated string".to_string())?;
            match b {
                b'"' => {
                    self.pos += 1;
                    return Ok(());
                }
                b'\\' => {
                    self.pos += 1;
                    let esc = self
                        .peek()
                        .ok_or_else(|| "unterminated escape".to_string())?;
                    self.pos += 1;
                    match esc {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                        b'u' => {
                            self.parse_hex4()?;
                        }
                        _ => return Err(format!("unsupported escape \\{}", esc as char)),
                    }
                }
                0x00..=0x1f => return Err("control character in string".into()),
                _ => self.pos += 1,
            }
        }
    }

    /// Skip one complete JSON value, including nested objects and arrays.
    fn skip_value(&mut self, depth: u8) -> Result<(), String> {
        if depth > 32 {
            return Err("nested value too deeply nested".into());
        }
        self.skip_ws();
        match self.peek() {
            Some(b'"') => self.skip_string(),
            Some(b't') => self.expect_literal(b"true"),
            Some(b'f') => self.expect_literal(b"false"),
            Some(b'n') => self.expect_literal(b"null"),
            Some(b'-') | Some(b'0'..=b'9') => {
                self.parse_number()?;
                Ok(())
            }
            Some(b'[') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_value(depth + 1)?;
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err("expected ',' or ']'".into()),
                    }
                }
            }
            Some(b'{') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_ws();
                    self.skip_string()?;
                    self.skip_ws();
                    self.expect(b':')?;
                    self.skip_value(depth + 1)?;
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err("expected ',' or '}'".into()),
                    }
                }
            }
            Some(b) => Err(format!("unexpected byte '{}'", b as char)),
            None => Err("unexpected end of line".into()),
        }
    }

    fn parse_number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut digits = 0usize;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
            digits += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
                digits += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            let mut exp_digits = 0;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
                exp_digits += 1;
            }
            if exp_digits == 0 {
                return Err("malformed exponent".into());
            }
        }
        if digits == 0 {
            return Err("malformed number".into());
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid utf-8 in number".to_string())?;
        let n: f64 = s.parse().map_err(|_| format!("invalid number '{s}'"))?;
        if !n.is_finite() {
            return Err(format!("non-finite number '{s}'"));
        }
        Ok(n)
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "seq={} fwd={:.2} back={:.2} left={:.2} right={:.2} jump={} sneak={} sprint={} dig={} place={} slot={} dyaw={:.3} dpitch={:.3} ui={} click={} click_button={} click_shift={} drag={} from_slot={} to_slot={} recipe={} take={}",
            self.seq,
            self.forward,
            self.back,
            self.left,
            self.right,
            self.jump,
            self.sneak,
            self.sprint,
            self.dig,
            self.place,
            self.slot,
            self.dyaw,
            self.dpitch,
            self.ui.as_str(),
            self.click,
            if self.click_right { "right" } else { "left" },
            self.click_shift,
            self.drag,
            self.from_slot,
            self.to_slot,
            self.recipe,
            self.take
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"{"seq":12,"forward":1,"back":0,"left":0,"right":0,"jump":0,"sneak":0,"sprint":0,"dig":0,"place":0,"slot":1,"dyaw":0.02,"dpitch":0.0}"#;

    #[test]
    fn parses_example() {
        let a = parse_action_line(EXAMPLE).unwrap();
        assert_eq!(a.seq, 12);
        assert_eq!(a.forward, 1.0);
        assert_eq!(a.back, 0.0);
        assert!(!a.jump);
        assert!(!a.dig);
        assert_eq!(a.slot, 1);
        assert!((a.dyaw - 0.02).abs() < 1e-6);
        assert_eq!(a.dpitch, 0.0);
    }

    #[test]
    fn parses_floats_bools_and_unknown_fields() {
        let line = r#"{"seq":3.0,"forward":0.75,"back":0.25,"jump":true,"dig":false,"sprint":"1","mood":"happy","nested":null,"slot":9}"#;
        let a = parse_action_line(line).unwrap();
        assert_eq!(a.seq, 3);
        assert_eq!(a.forward, 0.75);
        assert_eq!(a.back, 0.25);
        assert!(a.jump);
        assert!(!a.dig);
        assert!(a.sprint);
        assert_eq!(a.slot, 9);
    }

    #[test]
    fn movement_threshold_is_half() {
        let a = parse_action_line(r#"{"forward":0.49,"back":0.5,"left":0.51}"#).unwrap();
        let s = KeyState::from_action(&a);
        assert!(!s.forward);
        assert!(s.back);
        assert!(s.left);
    }

    #[test]
    fn slot_out_of_range_is_rejected() {
        assert!(parse_action_line(r#"{"slot":10}"#).is_err());
        assert!(parse_action_line(r#"{"slot":-1}"#).is_err());
        assert!(parse_action_line(r#"{"slot":0}"#).is_ok());
    }

    #[test]
    fn invalid_json_is_rejected() {
        assert!(parse_action_line("not json").is_err());
        assert!(parse_action_line(r#"{"forward":1"#).is_err());
        assert!(parse_action_line(r#"{"forward":1} trailing"#).is_err());
        assert!(parse_action_line(r#"{"forward":}"#).is_err());
    }

    #[test]
    fn latest_valid_line_wins() {
        let bytes = format!("{EXAMPLE}\n{{\"seq\":13,\"forward\":0}}\n{{partial").into_bytes();
        let (a, _, errors) = parse_latest(&bytes);
        let a = a.unwrap();
        assert_eq!(a.seq, 13);
        assert_eq!(a.forward, 0.0);
        assert_eq!(errors, 1); // {partial
    }

    #[test]
    fn partial_last_line_keeps_previous_action() {
        let bytes = format!("{EXAMPLE}\n{{\"seq\":13,\"forw").into_bytes();
        let (a, hash, errors) = parse_latest(&bytes);
        assert_eq!(a.unwrap().seq, 12);
        assert!(hash.is_some());
        assert_eq!(errors, 1);
    }

    #[test]
    fn blank_lines_are_ignored() {
        let bytes = format!("\r\n  \n{EXAMPLE}\r\n\n").into_bytes();
        let (a, _, errors) = parse_latest(&bytes);
        assert_eq!(a.unwrap().seq, 12);
        assert_eq!(errors, 0);
    }

    #[test]
    fn diff_only_transitions() {
        let a = KeyState {
            forward: true,
            slot: 1,
            ..Default::default()
        };
        let b = KeyState {
            forward: true,
            back: true,
            slot: 1,
            ..Default::default()
        };
        let ev = diff(a, b);
        assert_eq!(
            ev,
            vec![KeyEvent {
                key: Key::Back,
                down: true
            }]
        );
        assert!(diff(a, a).is_empty());
    }

    #[test]
    fn diff_releases_before_presses() {
        let a = KeyState {
            forward: true,
            ..Default::default()
        };
        let b = KeyState {
            back: true,
            ..Default::default()
        };
        let ev = diff(a, b);
        assert_eq!(
            ev,
            vec![
                KeyEvent {
                    key: Key::Forward,
                    down: false
                },
                KeyEvent {
                    key: Key::Back,
                    down: true
                }
            ]
        );
    }

    #[test]
    fn diff_releases_everything() {
        let a = KeyState {
            forward: true,
            back: true,
            left: true,
            right: true,
            jump: true,
            sneak: true,
            sprint: true,
            dig: true,
            place: true,
            slot: 4,
        };
        let ev = diff(a, KeyState::controls_released(4));
        assert_eq!(ev.len(), 9);
        assert!(ev.iter().all(|e| !e.down));
        assert!(ev.iter().any(|e| e.key == Key::Dig));
        assert!(ev.iter().any(|e| e.key == Key::Place));
    }

    #[test]
    fn slot_change_emits_one_tap_down() {
        let a = KeyState {
            slot: 1,
            ..Default::default()
        };
        let b = KeyState {
            slot: 3,
            ..Default::default()
        };
        let ev = diff(a, b);
        assert_eq!(
            ev,
            vec![KeyEvent {
                key: Key::Slot(3),
                down: true
            }]
        );
        // Same selection is not re-tapped.
        assert!(diff(b, b).is_empty());
        // Unknown slot 0 does not tap.
        assert!(diff(
            KeyState {
                slot: 3,
                ..Default::default()
            },
            KeyState {
                slot: 0,
                ..Default::default()
            }
        )
        .is_empty());
    }

    #[test]
    fn stale_tracker_timeout() {
        let t0 = Instant::now();
        let mut s = StaleTracker::new(500, t0);
        assert!(!s.is_stale(t0 + Duration::from_millis(499)));
        assert!(!s.is_stale(t0 + Duration::from_millis(500)));
        assert!(s.is_stale(t0 + Duration::from_millis(501)));
        s.mark_fresh(t0 + Duration::from_millis(400));
        assert!(!s.is_stale(t0 + Duration::from_millis(899)));
        assert!(s.is_stale(t0 + Duration::from_millis(901)));
    }

    #[test]
    fn keymap_matches_luanti_defaults() {
        let m = KeyMap::default();
        assert_eq!(m.vk(Key::Forward), 0x57);
        assert_eq!(m.vk(Key::Back), 0x53);
        assert_eq!(m.vk(Key::Left), 0x41);
        assert_eq!(m.vk(Key::Right), 0x44);
        assert_eq!(m.vk(Key::Jump), 0x20);
        assert_eq!(m.vk(Key::Sneak), 0x10);
        assert_eq!(m.vk(Key::Sprint), 0x45); // aux1
        assert_eq!(m.vk(Key::Slot(1)), 0x31);
        assert_eq!(m.vk(Key::Slot(9)), 0x39);
    }

    #[test]
    fn sprint_flag_uses_aux1_key() {
        let a = parse_action_line(r#"{"sprint":1,"forward":1}"#).unwrap();
        let s = KeyState::from_action(&a);
        assert!(s.sprint && s.forward);
        let m = KeyMap::default();
        assert_eq!(m.vk(Key::Sprint), 0x45);
    }

    fn temp_action_path(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "ferncove_player_test_{}_{}_{}_{}.jsonl",
            std::process::id(),
            tag,
            nanos,
            n
        ))
    }

    #[test]
    fn read_snapshot_from_temp_file() {
        let path = temp_action_path("snapshot");
        std::fs::write(&path, format!("{EXAMPLE}\n")).unwrap();
        let snap = read_snapshot(&path).unwrap();
        assert_eq!(snap.action.unwrap().seq, 12);
        assert_eq!(snap.parse_errors, 0);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn snapshot_reader_reuses_buffer_and_sees_updates() {
        let path = temp_action_path("reader");
        std::fs::write(&path, format!("{EXAMPLE}\n")).unwrap();
        let mut reader = SnapshotReader::new();
        let first = reader.read(&path).unwrap();
        assert_eq!(first.action.unwrap().seq, 12);
        std::fs::write(&path, "{\"seq\":13,\"forward\":0.5}\n").unwrap();
        let second = reader.read(&path).unwrap();
        let a = second.action.unwrap();
        assert_eq!(a.seq, 13);
        assert_eq!(a.forward, 0.5);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn unknown_nested_fields_are_ignored() {
        let line = r#"{"seq":4,"meta":{"a":[1,2,{"b":"x"}],"ok":true,"nil":null},"tags":["a","b"],"forward":1}"#;
        let a = parse_action_line(line).unwrap();
        assert_eq!(a.seq, 4);
        assert_eq!(a.forward, 1.0);
        assert!(parse_action_line(r#"{"meta":[1,2}"#).is_err());
        assert!(parse_action_line(r#"{"meta":{"a":1,}}"#).is_err());
        assert!(parse_action_line(r#"{"meta":"bad\q"}"#).is_err());
        let deep = format!("{{\"meta\":{}{}}}", "[".repeat(40), "]".repeat(40));
        assert!(parse_action_line(&deep).is_err());
    }

    #[test]
    fn rejects_overflowing_f32_fields() {
        assert!(parse_action_line(r#"{"dyaw":1e300}"#).is_err());
        assert!(parse_action_line(r#"{"dpitch":-1e300}"#).is_err());
        assert!(parse_action_line(r#"{"forward":1e300}"#).is_err());
        assert!(parse_action_line(r#"{"dyaw":1.5,"note":"héllo \u00e9"}"#).is_ok());
    }

    #[test]
    fn parse_latest_tolerates_bom_and_unicode_whitespace() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(EXAMPLE.as_bytes());
        bytes.extend_from_slice("\r\n\u{00a0}\n".as_bytes());
        let (a, hash, errors) = parse_latest(&bytes);
        assert_eq!(a.unwrap().seq, 12);
        assert!(hash.is_some());
        assert_eq!(errors, 0);
    }

    #[test]
    #[ignore = "microbenchmark; run with --ignored --nocapture"]
    fn bench_parse_and_snapshot_read() {
        use std::hint::black_box;
        let bytes = (0..200)
            .map(|_| EXAMPLE)
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes();
        let iters = 200usize;

        // Old parse_latest behavior: lossy String per line + double trim +
        // parse_action_line per line.
        let t = Instant::now();
        for _ in 0..iters {
            let mut action = None;
            let mut hash = None;
            let mut errors = 0usize;
            for raw in bytes.split(|&b| b == b'\n') {
                let text = String::from_utf8_lossy(raw);
                let text = text
                    .trim_matches(|c: char| c == '\r' || c == '\u{feff}' || c.is_whitespace());
                if text.is_empty() {
                    continue;
                }
                match parse_action_line(text) {
                    Ok(a) => {
                        action = Some(a);
                        hash = Some(fnv1a(text.as_bytes()));
                    }
                    Err(_) => errors += 1,
                }
            }
            black_box((action, hash, errors));
        }
        let old_parse = t.elapsed().as_secs_f64() * 1e6 / iters as f64;

        let t = Instant::now();
        for _ in 0..iters {
            black_box(parse_latest(black_box(&bytes)));
        }
        let new_parse = t.elapsed().as_secs_f64() * 1e6 / iters as f64;
        println!(
            "parse_latest 200-line/{}B: old {:.1} us/op -> new {:.1} us/op ({:.2}x)",
            bytes.len(),
            old_parse,
            new_parse,
            old_parse / new_parse
        );

        let one = format!("{EXAMPLE}\n").into_bytes();
        let t = Instant::now();
        for _ in 0..iters {
            black_box(parse_latest(black_box(&one)));
        }
        let one_parse = t.elapsed().as_secs_f64() * 1e6 / iters as f64;
        println!(
            "parse_latest 1-line/{}B: {:.2} us/op (incl. 1 fnv1a of line)",
            one.len(),
            one_parse
        );

        let path = temp_action_path("bench");
        std::fs::write(&path, &one).unwrap();
        let reads = 1000usize;
        let t = Instant::now();
        for _ in 0..reads {
            let meta = std::fs::metadata(&path).unwrap();
            let mtime = meta.modified().ok();
            let bytes = std::fs::read(&path).unwrap();
            let (action, line_hash, parse_errors) = parse_latest(&bytes);
            black_box(Snapshot {
                action,
                line_hash,
                mtime,
                file_hash: fnv1a(&bytes),
                parse_errors,
            });
        }
        let old_read = t.elapsed().as_secs_f64() * 1e6 / reads as f64;

        let mut reader = SnapshotReader::new();
        let t = Instant::now();
        for _ in 0..reads {
            black_box(reader.read(black_box(&path)).unwrap());
        }
        let new_read = t.elapsed().as_secs_f64() * 1e6 / reads as f64;
        println!(
            "read snapshot 1-line: metadata+read+parse {:.2} us/op -> SnapshotReader {:.2} us/op ({:.2}x)",
            old_read,
            new_read,
            old_read / new_read
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn old_lines_have_no_ui_action() {
        let a = parse_action_line(EXAMPLE).unwrap();
        assert_eq!(a.ui, Ui::None);
        assert_eq!(a.click, 0);
        assert!(!a.click_right);
        assert!(!a.click_shift);
        assert!(!a.drag);
        assert_eq!(a.from_slot, 0);
        assert_eq!(a.to_slot, 0);
        assert_eq!(a.recipe, 0);
        assert!(!a.take);
        let d = Action::default();
        assert_eq!(d.ui, Ui::None);
        assert_eq!(d.click, 0);
    }

    #[test]
    fn parses_ui_schema() {
        let line = r#"{"seq":7,"ui":"inventory","click":11,"click_button":"right","click_shift":true,"drag":true,"from_slot":11,"to_slot":6,"recipe":3,"take":true}"#;
        let a = parse_action_line(line).unwrap();
        assert_eq!(a.seq, 7);
        assert_eq!(a.ui, Ui::Inventory);
        assert_eq!(a.click, 11);
        assert!(a.click_right);
        assert!(a.click_shift);
        assert!(a.drag);
        assert_eq!(a.from_slot, 11);
        assert_eq!(a.to_slot, 6);
        assert_eq!(a.recipe, 3);
        assert!(a.take);
        assert!(a.to_string().contains("ui=inventory"));
        assert!(a.to_string().contains("click_button=right"));
    }

    #[test]
    fn accepts_ui_aliases_and_case() {
        for (text, want) in [
            ("craft", Ui::Craft),
            ("crafting_table", Ui::Craft),
            ("Chest", Ui::Chest),
            ("furnace", Ui::Furnace),
            ("none", Ui::None),
        ] {
            let line = format!(r#"{{"ui":"{text}"}}"#);
            assert_eq!(parse_action_line(&line).unwrap().ui, want);
        }
    }

    #[test]
    fn rejects_unknown_ui_and_bad_button() {
        assert!(parse_action_line(r#"{"ui":"anvil"}"#).is_err());
        assert!(parse_action_line(r#"{"ui":3}"#).is_err());
        assert!(parse_action_line(r#"{"click_button":"middle"}"#).is_err());
    }

    #[test]
    fn rejects_ui_slot_out_of_range() {
        assert!(parse_action_line(r#"{"ui":"inventory","click":47}"#).is_err());
        assert!(parse_action_line(r#"{"ui":"craft","click":47}"#).is_err());
        assert!(parse_action_line(r#"{"ui":"chest","click":64}"#).is_err());
        assert!(parse_action_line(r#"{"ui":"furnace","click":40}"#).is_err());
        assert!(parse_action_line(r#"{"ui":"inventory","from_slot":0,"to_slot":46}"#).is_ok());
        // click is ignored without a UI, so a large value is forward-compatible.
        assert!(parse_action_line(r#"{"click":99}"#).is_ok());
        assert!(parse_action_line(r#"{"recipe":51}"#).is_err());
        assert!(parse_action_line(r#"{"recipe":50}"#).is_ok());
    }

    #[test]
    fn ui_slot_counts_and_outputs() {
        assert_eq!(Ui::None.slot_count(), 0);
        assert_eq!(Ui::Inventory.slot_count(), 46);
        assert_eq!(Ui::Craft.slot_count(), 46);
        assert_eq!(Ui::Chest.slot_count(), 63);
        assert_eq!(Ui::Furnace.slot_count(), 39);
        assert_eq!(Ui::Inventory.output_slot(), Some(10));
        assert_eq!(Ui::Craft.output_slot(), Some(10));
        assert_eq!(Ui::Furnace.output_slot(), Some(3));
        assert_eq!(Ui::Chest.output_slot(), None);
        assert_eq!(Ui::None.output_slot(), None);
    }

    #[test]
    fn inventory_slot_coordinates() {
        let cases = [
            (1, (124, 61)),
            (4, (124, 207)),
            (5, (319, 207)),
            (6, (368, 81)),
            (9, (416, 129)),
            (10, (514, 86)),
            (11, (124, 264)),
            (19, (514, 264)),
            (20, (124, 312)),
            (37, (514, 361)),
            (38, (124, 418)),
            (46, (514, 418)),
        ];
        for (i, want) in cases {
            assert_eq!(slot_center(Ui::Inventory, i), Some(want), "slot {i}");
        }
        assert_eq!(slot_center(Ui::Inventory, 0), None);
        assert_eq!(slot_center(Ui::Inventory, 47), None);
    }

    #[test]
    fn craft_slot_coordinates() {
        let cases = [
            (1, (197, 85)),
            (3, (294, 85)),
            (4, (197, 133)),
            (9, (294, 182)),
            (10, (429, 134)),
            (11, (124, 254)),
            (37, (514, 351)),
            (38, (124, 408)),
            (46, (514, 408)),
        ];
        for (i, want) in cases {
            assert_eq!(slot_center(Ui::Craft, i), Some(want), "slot {i}");
        }
    }

    #[test]
    fn chest_and_furnace_slot_coordinates() {
        let chest = [
            (1, (124, 85)),
            (9, (514, 85)),
            (10, (124, 133)),
            (27, (514, 182)),
            (28, (124, 254)),
            (54, (514, 351)),
            (55, (124, 408)),
            (63, (514, 408)),
        ];
        for (i, want) in chest {
            assert_eq!(slot_center(Ui::Chest, i), Some(want), "slot {i}");
        }
        let furnace = [
            (1, (246, 85)),
            (2, (246, 182)),
            (3, (417, 134)),
            (4, (124, 254)),
            (39, (514, 408)),
        ];
        for (i, want) in furnace {
            assert_eq!(slot_center(Ui::Furnace, i), Some(want), "slot {i}");
        }
    }

    #[test]
    fn recipe_book_coordinates() {
        assert_eq!(recipe_cell_center(1), Some((117, 105)));
        assert_eq!(recipe_cell_center(2), Some((162, 105)));
        assert_eq!(recipe_cell_center(10), Some((523, 105)));
        assert_eq!(recipe_cell_center(11), Some((117, 149)));
        assert_eq!(recipe_cell_center(50), Some((523, 281)));
        assert_eq!(recipe_cell_center(0), None);
        assert_eq!(recipe_cell_center(51), None);
        assert_eq!(recipe_book_button(Ui::Inventory), Some((368, 207)));
        assert_eq!(recipe_book_button(Ui::Craft), Some((124, 134)));
        assert_eq!(recipe_book_button(Ui::Furnace), Some((416, 79)));
        assert_eq!(recipe_book_button(Ui::Chest), None);
    }

    #[test]
    fn every_slot_center_is_on_screen_and_distinct() {
        let (w, h) = screen_bounds();
        for ui in [Ui::Inventory, Ui::Craft, Ui::Chest, Ui::Furnace] {
            let centers = all_centers(ui);
            assert_eq!(centers.len() as u8, ui.slot_count());
            let mut seen = std::collections::HashSet::new();
            for (i, x, y) in centers {
                assert!(x > 0 && x < w, "{ui:?} slot {i} x={x}");
                assert!(y > 0 && y < h, "{ui:?} slot {i} y={y}");
                assert!(seen.insert((x, y)), "{ui:?} duplicate centre at slot {i}");
            }
        }
    }

    #[test]
    fn slot_labels_follow_the_documented_order() {
        assert_eq!(slot_label(Ui::Inventory, 1), "armor1");
        assert_eq!(slot_label(Ui::Inventory, 6), "craft1");
        assert_eq!(slot_label(Ui::Inventory, 10), "craftpreview");
        assert_eq!(slot_label(Ui::Inventory, 11), "main10");
        assert_eq!(slot_label(Ui::Inventory, 37), "main36");
        assert_eq!(slot_label(Ui::Inventory, 38), "hotbar1");
        assert_eq!(slot_label(Ui::Chest, 1), "chest1");
        assert_eq!(slot_label(Ui::Chest, 28), "main10");
        assert_eq!(slot_label(Ui::Furnace, 3), "dst");
        assert_eq!(slot_label(Ui::Furnace, 39), "hotbar9");
    }
}
