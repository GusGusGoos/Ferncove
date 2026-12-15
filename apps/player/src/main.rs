//! ferncove-player: drive a stock Luanti client from a tiny JSONL action file.
//!
//! This is a standalone test/agent tool. It does not link to miniAGI and does
//! not use the GPU.

mod action;
mod win;

use action::{
    diff, recipe_book_button, recipe_cell_center, slot_center, slot_label, Action, Key, KeyEvent,
    KeyMap, KeyState, SnapshotReader, StaleTracker, Ui,
};
use std::env;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

static STOP: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn ctrl_handler(_ctrl_type: u32) -> win::BOOL {
    STOP.store(true, Ordering::SeqCst);
    1 // handled: let the main loop release keys before exiting
}

// Measured on Windows 11 with Luanti mouse_sensitivity=0.2: a relative
// mouse_event of 115 counts changed yaw by 0.454 rad and 72 counts changed
// pitch by 0.284 rad, i.e. ~0.226 deg/count instead of the nominal 0.2.
// 253.2 counts/radian makes dyaw/dpitch come out in the requested radians on
// this machine. Override with --look-scale (286.4789 is the nominal value).
const DEFAULT_LOOK_SCALE: f64 = 253.2;
const UI_CLIENT_W: i32 = 640;
const UI_CLIENT_H: i32 = 480;
const USAGE: &str = r#"ferncove-player - drive a stock Luanti client with direct Win32 messages

USAGE:
  ferncove-player.exe --actions <path> [options]

REQUIRED:
  --actions <path>          JSONL action file; latest valid line wins

WINDOW:
  --hwnd <decimal|0xhex>    use this window handle directly
  --process-name <name>     executable to find (default: luanti.exe)
  --pid <decimal>           only consider this process id
  --discover                print the discovered window and exit
  --focus                   try to keep the client foreground (retries at
                            start and after focus loss; Alt-tap fallback)

LOOP:
  --poll-ms <n>             action-file poll interval (default: 10)
  --stale-ms <n>            release controls after this long without a write (default: 500)
  --log <path>              append log lines to this file as well as stdout
  --buttons <post|mouse>    mouse-button injection path (default: post)
  --no-look                 do not inject dyaw/dpitch mouse motion
  --look-scale <f>          mouse counts per radian (default: 253.2, measured
                            on Win11 at Luanti mouse_sensitivity=0.2; use
                            286.4789 for the nominal no-acceleration value)

KEY OVERRIDES (decimal or 0x hex, Windows virtual-key codes 1..255):
  --key-forward <vk>  --key-back <vk>  --key-left <vk>  --key-right <vk>
  --key-jump <vk>     --key-sneak <vk> --key-sprint <vk>
  --key-slot-base <vk>  (default 0x31, i.e. '1'; max 0xF7 for slots 1..9)
  --key-inventory <vk>  (default 0x49, i.e. 'I')

ACTION FILE (one object per line; unknown fields are ignored):
  {"seq":12,"forward":1,"back":0,"left":0,"right":0,"jump":0,"sneak":0,
   "sprint":0,"dig":0,"place":0,"slot":1,"dyaw":0.02,"dpitch":0.0,
   "ui":"inventory","click":11,"click_button":"left","click_shift":0,
   "drag":0,"from_slot":0,"to_slot":0,"recipe":0,"take":0}

  Movement fields are 0..1; a key is held at >= 0.5. sprint is Mineclonia
  aux1 (E default) + forward. slot is 1..9. dyaw/dpitch are radians per new
  seq. The file must be rewritten at least every 500 ms, even while holding.

UI FIELDS (one-shot; clear a field before repeating the same action):
  ui           none|inventory|craft|chest|furnace. Changing it closes the old
               formspec and opens the new one: inventory taps keymap_inventory
               (I); craft/chest/furnace right-clicks the aimed block.
  click        1-based slot in the ui's coordinate table; 0 = no click.
  click_button left (default) or right.
  click_shift  hold Shift for click/take. Changing click_button or click_shift
               for the same click slot counts as a new click.
  drag         press from_slot, move to to_slot, release.
  recipe       1-based item cell on page 1 of the recipe book (max 50); opens
               the book from inventory/craft, then selects that recipe.
  take         shift-click the ui's output slot (inventory/craft: 10,
               furnace: 3). Chests have no output slot.

UI slot tables are for a 640x480 client area, gui_scaling=1.0, hud_scaling=1.0.
UI clicks/drags are skipped (with a warning) when the client area is not
640x480. Inventory is 1-4 armor, 5 offhand, 6-9 craft grid, 10 preview, 11-37
main, 38-46 hotbar. Craft is 1-9 grid, 10 preview, 11-37 main, 38-46 hotbar.
Chest is 1-27 chest, 28-54 main, 55-63 hotbar. Furnace is 1 src, 2 fuel, 3 dst,
4-30 main, 31-39 hotbar. See REPORT.md for the exact pixel centres.
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ButtonMode {
    Post,
    Mouse,
}

#[derive(Clone, Debug)]
struct Args {
    actions: PathBuf,
    hwnd: Option<win::HWND>,
    process_name: String,
    pid: Option<u32>,
    poll_ms: u64,
    stale_ms: u64,
    log: Option<PathBuf>,
    buttons: ButtonMode,
    no_look: bool,
    look_scale: f64,
    focus: bool,
    discover: bool,
    keymap: KeyMap,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            actions: PathBuf::new(),
            hwnd: None,
            process_name: "luanti.exe".into(),
            pid: None,
            poll_ms: 10,
            stale_ms: 500,
            log: None,
            buttons: ButtonMode::Post,
            no_look: false,
            look_scale: DEFAULT_LOOK_SCALE,
            focus: false,
            discover: false,
            keymap: KeyMap::default(),
        }
    }
}

fn parse_u32(text: &str, what: &str) -> Result<u32, String> {
    let t = text.trim();
    let v = if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).map_err(|_| format!("invalid {what}: {text}"))?
    } else {
        t.parse::<u32>().map_err(|_| format!("invalid {what}: {text}"))?
    };
    Ok(v)
}

fn parse_hwnd(text: &str) -> Result<win::HWND, String> {
    let t = text.trim();
    let v = if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16).map_err(|_| format!("invalid hwnd: {text}"))?
    } else {
        t.parse::<i64>().map_err(|_| format!("invalid hwnd: {text}"))?
    };
    Ok(v as win::HWND)
}

fn parse_vk(text: &str) -> Result<u32, String> {
    let v = parse_u32(text, "virtual-key code")?;
    if v == 0 || v > 0xFF {
        return Err(format!("virtual-key code out of range 1..255: {text}"));
    }
    Ok(v)
}

fn parse_args<I: Iterator<Item = String>>(mut it: I) -> Result<Option<Args>, String> {
    let mut a = Args::default();
    while let Some(arg) = it.next() {
        let mut need = |name: &str| -> Result<String, String> {
            it.next()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match arg.as_str() {
            "--actions" => a.actions = PathBuf::from(need("--actions")?),
            "--hwnd" => a.hwnd = Some(parse_hwnd(&need("--hwnd")?)?),
            "--process-name" => a.process_name = need("--process-name")?,
            "--pid" => {
                let v = parse_u32(&need("--pid")?, "pid")?;
                if v == 0 {
                    return Err("--pid must be greater than 0".into());
                }
                a.pid = Some(v);
            }
            "--poll-ms" => {
                let v = parse_u32(&need("--poll-ms")?, "poll interval")?;
                if v == 0 {
                    return Err("--poll-ms must be at least 1".into());
                }
                a.poll_ms = v as u64;
            }
            "--stale-ms" => {
                let v = parse_u32(&need("--stale-ms")?, "stale timeout")?;
                if v == 0 {
                    return Err("--stale-ms must be at least 1".into());
                }
                a.stale_ms = v as u64;
            }
            "--log" => a.log = Some(PathBuf::from(need("--log")?)),
            "--buttons" => {
                let v = need("--buttons")?;
                a.buttons = match v.to_ascii_lowercase().as_str() {
                    "post" => ButtonMode::Post,
                    "mouse" => ButtonMode::Mouse,
                    _ => return Err(format!("--buttons must be post or mouse (got {v})")),
                };
            }
            "--no-look" => a.no_look = true,
            "--look-scale" => {
                let raw = need("--look-scale")?;
                let v: f64 = raw
                    .parse()
                    .map_err(|_| format!("invalid --look-scale: {raw}"))?;
                if !v.is_finite() || v <= 0.0 {
                    return Err(format!("--look-scale must be positive and finite (got {raw})"));
                }
                a.look_scale = v;
            }
            "--focus" => a.focus = true,
            "--discover" => a.discover = true,
            "--key-forward" => a.keymap.forward = parse_vk(&need("--key-forward")?)?,
            "--key-back" => a.keymap.back = parse_vk(&need("--key-back")?)?,
            "--key-left" => a.keymap.left = parse_vk(&need("--key-left")?)?,
            "--key-right" => a.keymap.right = parse_vk(&need("--key-right")?)?,
            "--key-jump" => a.keymap.jump = parse_vk(&need("--key-jump")?)?,
            "--key-sneak" => a.keymap.sneak = parse_vk(&need("--key-sneak")?)?,
            "--key-sprint" => a.keymap.sprint = parse_vk(&need("--key-sprint")?)?,
            "--key-slot-base" => {
                let v = parse_vk(&need("--key-slot-base")?)?;
                if v > 0xF7 {
                    return Err(format!(
                        "--key-slot-base {v:#X} is too high: slots 1..9 need VK <= 0xFF"
                    ));
                }
                a.keymap.slot_base = v;
            }
            "--key-inventory" => a.keymap.inventory = parse_vk(&need("--key-inventory")?)?,
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(None);
            }
            "--version" => {
                println!("ferncove-player {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    if a.actions.as_os_str().is_empty() && !a.discover {
        return Err("--actions is required (or use --discover)".into());
    }
    Ok(Some(a))
}

struct Logger {
    start: Instant,
    file: Option<File>,
    stdout: io::Stdout,
}

impl Logger {
    fn new(path: Option<&Path>) -> Result<Self, String> {
        let file = match path {
            Some(p) => Some(
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(p)
                    .map_err(|e| format!("cannot open log {}: {e}", p.display()))?,
            ),
            None => None,
        };
        Ok(Self {
            start: Instant::now(),
            file,
            stdout: io::stdout(),
        })
    }

    fn log(&mut self, msg: impl AsRef<str>) {
        let line = format!("[{:>8}ms] {}", self.start.elapsed().as_millis(), msg.as_ref());
        // Never panic if the console/stdout pipe is closed or full.
        {
            let mut out = self.stdout.lock();
            let _ = writeln!(out, "{line}");
        }
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{line}");
            let _ = f.flush();
        }
    }
}

struct Target {
    hwnd: win::HWND,
    description: String,
}

fn resolve_target(a: &Args, log: &mut Logger) -> Result<Target, String> {
    if let Some(hwnd) = a.hwnd {
        if !win::is_window(hwnd) {
            return Err(format!("--hwnd {hwnd} is not a valid window"));
        }
        let title = win::window_title(hwnd);
        return Ok(Target {
            hwnd,
            description: format!("hwnd={hwnd} title=\"{title}\" (explicit)"),
        });
    }

    let pids = if let Some(pid) = a.pid {
        vec![pid]
    } else {
        let pids = win::find_process_ids(&a.process_name)?;
        if pids.is_empty() {
            return Err(format!("no process named {} found", a.process_name));
        }
        pids
    };

    let mut best: Option<win::WindowInfo> = None;
    for pid in pids {
        if let Some(info) = win::find_main_window(pid) {
            if best.as_ref().map_or(true, |b| info.area() > b.area()) {
                best = Some(info);
            }
        }
    }
    match best {
        Some(info) => {
            log.log(format!("found window: {}", info.describe()));
            Ok(Target {
                hwnd: info.hwnd,
                description: info.describe(),
            })
        }
        None => Err(match a.pid {
            Some(pid) => format!("pid {pid} has no visible top-level window"),
            None => format!("process {} has no visible top-level window", a.process_name),
        }),
    }
}

/// Click edge signature: a click is new when the slot, button, or shift state
/// changes. Slot 0 means "no click".
type ClickSig = (u8, bool, bool);

fn click_signature(a: &Action) -> ClickSig {
    if a.click == 0 {
        (0, false, false)
    } else {
        (a.click, a.click_right, a.click_shift)
    }
}

struct Injector {
    hwnd: win::HWND,
    keymap: KeyMap,
    buttons: ButtonMode,
    applied: KeyState,
    /// Formspec this injector believes is open.
    ui: Ui,
    /// The mcl_craftguide formspec has replaced the base UI.
    recipe_open: bool,
    // One-shot edge trackers. A verb fires only when its field changes.
    last_click: ClickSig,
    last_recipe: u8,
    last_take: bool,
    last_drag: (u8, u8),
    /// Rate-limit for repeated open-skip warnings while unfocused.
    last_open_skip: Option<Instant>,
}

const VK_ESCAPE: u32 = 0x1B;
const VK_SHIFT: u8 = 0x10;

impl Injector {
    fn new(hwnd: win::HWND, keymap: KeyMap, buttons: ButtonMode, applied: KeyState) -> Self {
        Self {
            hwnd,
            keymap,
            buttons,
            applied,
            ui: Ui::None,
            recipe_open: false,
            last_click: (0, false, false),
            last_recipe: 0,
            last_take: false,
            last_drag: (0, 0),
            last_open_skip: None,
        }
    }

    fn reset_ui_verbs(&mut self) {
        self.last_click = (0, false, false);
        self.last_recipe = 0;
        self.last_take = false;
        self.last_drag = (0, 0);
    }

    fn consume_ui_verbs(&mut self, a: &Action) {
        self.last_click = click_signature(a);
        self.last_recipe = a.recipe;
        self.last_take = a.take;
        self.last_drag = if a.drag {
            (a.from_slot, a.to_slot)
        } else {
            (0, 0)
        };
    }

    fn tap_key(&self, vk: u32, name: &str, log: &mut Logger) -> bool {
        let ok = win::post_key(self.hwnd, vk, true);
        thread::sleep(Duration::from_millis(60));
        let ok2 = win::post_key(self.hwnd, vk, false);
        let ok = ok && ok2;
        log.log(format!(
            "{name} tap vk=0x{vk:02X} ({})",
            if ok { "ok" } else { "post failed" }
        ));
        ok
    }

    fn foreground(&self) -> bool {
        win::is_foreground(self.hwnd)
    }

    /// Open a formspec. Inventory uses keymap_inventory; the block-backed UIs
    /// use a real right-click on the crosshair, so the client must be aimed at
    /// the block. The caller is responsible for writing zero movement in the
    /// same action line. Returns false when the open was skipped or failed;
    /// state is not committed in that case so a later poll can retry.
    fn open_ui(&mut self, ui: Ui, log: &mut Logger) -> bool {
        if ui == Ui::None {
            return self.close_ui(log);
        }
        if self.ui == ui && !self.recipe_open {
            return true;
        }
        if self.ui != Ui::None || self.recipe_open {
            if !self.close_ui(log) {
                return false;
            }
        }
        self.apply(KeyState::controls_released(self.applied.slot), log);
        let opened = match ui {
            Ui::Inventory => {
                let vk = self.keymap.vk(Key::Inventory);
                let ok = self.tap_key(vk, "inventory open", log);
                if ok {
                    thread::sleep(Duration::from_millis(450));
                }
                ok
            }
            Ui::Craft | Ui::Chest | Ui::Furnace => {
                if self.foreground() {
                    win::mouse_button_global(true, true);
                    thread::sleep(Duration::from_millis(50));
                    win::mouse_button_global(true, false);
                    thread::sleep(Duration::from_millis(550));
                    log.log(format!(
                        "ui {}: right-clicked crosshair to open the aimed block",
                        ui.as_str()
                    ));
                    true
                } else {
                    let now = Instant::now();
                    if self
                        .last_open_skip
                        .map_or(true, |t| now.duration_since(t) >= Duration::from_secs(2))
                    {
                        self.last_open_skip = Some(now);
                        log.log(format!(
                            "ui {} open skipped: client is not foreground (aim the crosshair at the block)",
                            ui.as_str()
                        ));
                    }
                    false
                }
            }
            Ui::None => true,
        };
        if !opened {
            return false;
        }
        self.last_open_skip = None;
        self.ui = ui;
        self.recipe_open = false;
        log.log(format!("ui {} open requested", ui.as_str()));
        true
    }

    fn close_ui(&mut self, log: &mut Logger) -> bool {
        if self.ui == Ui::None && !self.recipe_open {
            return true;
        }
        let ok = self.tap_key(VK_ESCAPE, "ui close (Escape)", log);
        if !ok {
            // Keep the believed UI state so a later poll can retry the close
            // instead of pretending the formspec is gone.
            return false;
        }
        thread::sleep(Duration::from_millis(350));
        log.log(format!(
            "ui {} closed{}",
            self.ui.as_str(),
            if self.recipe_open { " (recipe book)" } else { "" }
        ));
        self.ui = Ui::None;
        self.recipe_open = false;
        self.reset_ui_verbs();
        true
    }

    /// The slot coordinate tables assume a 640x480 client area at
    /// gui_scaling=1.0. Refuse to click if the window was resized or the
    /// client config differs instead of clicking a wrong slot.
    fn ui_geometry_ok(&self, log: &mut Logger) -> bool {
        match win::client_rect(self.hwnd) {
            Some(r) if r.width() == UI_CLIENT_W && r.height() == UI_CLIENT_H => true,
            Some(r) => {
                log.log(format!(
                    "ui click/drag skipped: client area {}x{} != {}x{} (slot tables assume {}x{})",
                    r.width(),
                    r.height(),
                    UI_CLIENT_W,
                    UI_CLIENT_H,
                    UI_CLIENT_W,
                    UI_CLIENT_H
                ));
                false
            }
            None => {
                log.log("ui click/drag skipped: could not read client rect");
                false
            }
        }
    }

    /// Move the real cursor to the client pixel and click. Luanti's GUI reads
    /// absolute mouse coordinates, so this path is separate from relative
    /// mouse look.
    fn ui_click_xy(&self, x: i32, y: i32, right: bool, shift: bool, log: &mut Logger) -> bool {
        if !self.foreground() {
            log.log(format!(
                "ui click ({x},{y}) skipped: client is not foreground"
            ));
            return false;
        }
        if !self.ui_geometry_ok(log) {
            return false;
        }
        let Some((sx, sy)) = win::client_to_screen(self.hwnd, x, y) else {
            log.log(format!("ui click ({x},{y}) failed: ClientToScreen"));
            return false;
        };
        if !win::set_cursor_pos(sx, sy) {
            log.log(format!("ui click ({x},{y}) failed: SetCursorPos"));
            return false;
        }
        let _ = win::nudge_cursor(sx, sy);
        thread::sleep(Duration::from_millis(40));
        if !self.foreground() {
            log.log(format!("ui click ({x},{y}) aborted: focus lost"));
            return false;
        }
        if shift {
            win::key_global(VK_SHIFT, true);
            thread::sleep(Duration::from_millis(30));
            if !self.foreground() {
                win::key_global(VK_SHIFT, false);
                log.log(format!("ui click ({x},{y}) aborted: focus lost"));
                return false;
            }
        }
        win::mouse_button_global(right, true);
        thread::sleep(Duration::from_millis(55));
        win::mouse_button_global(right, false);
        if shift {
            thread::sleep(Duration::from_millis(30));
            win::key_global(VK_SHIFT, false);
        }
        thread::sleep(Duration::from_millis(120));
        log.log(format!(
            "ui click {} at client ({x},{y}) screen ({sx},{sy}){}",
            if right { "right" } else { "left" },
            if shift { " shift" } else { "" }
        ));
        true
    }

    fn ui_drag_xy(&self, from: (i32, i32), to: (i32, i32), log: &mut Logger) -> bool {
        if !self.foreground() {
            log.log("ui drag skipped: client is not foreground");
            return false;
        }
        if !self.ui_geometry_ok(log) {
            return false;
        }
        let Some((fx, fy)) = win::client_to_screen(self.hwnd, from.0, from.1) else {
            log.log("ui drag failed: ClientToScreen (from)");
            return false;
        };
        let Some((tx, ty)) = win::client_to_screen(self.hwnd, to.0, to.1) else {
            log.log("ui drag failed: ClientToScreen (to)");
            return false;
        };
        if !win::set_cursor_pos(fx, fy) {
            log.log("ui drag failed: SetCursorPos (from)");
            return false;
        }
        let _ = win::nudge_cursor(fx, fy);
        thread::sleep(Duration::from_millis(50));
        if !self.foreground() {
            log.log("ui drag aborted: focus lost");
            return false;
        }
        win::mouse_button_global(false, true);
        thread::sleep(Duration::from_millis(120));
        if !self.foreground() {
            log.log("ui drag aborted: focus lost; releasing mouse button");
            win::mouse_button_global(false, false);
            return false;
        }
        if !win::set_cursor_pos(tx, ty) {
            log.log("ui drag failed: SetCursorPos (to); releasing mouse button");
            win::mouse_button_global(false, false);
            return false;
        }
        let _ = win::nudge_cursor(tx, ty);
        thread::sleep(Duration::from_millis(250));
        win::mouse_button_global(false, false);
        thread::sleep(Duration::from_millis(150));
        log.log(format!(
            "ui drag left ({},{}) -> ({},{}) screen ({fx},{fy}) -> ({tx},{ty})",
            from.0, from.1, to.0, to.1
        ));
        true
    }

    fn click_slot(&self, slot: u8, right: bool, shift: bool, log: &mut Logger) {
        let Some((x, y)) = slot_center(self.ui, slot) else {
            log.log(format!(
                "ui click ignored: slot {slot} is not in ui={}",
                self.ui.as_str()
            ));
            return;
        };
        log.log(format!(
            "ui click slot {slot} ({}) in ui={}",
            slot_label(self.ui, slot),
            self.ui.as_str()
        ));
        self.ui_click_xy(x, y, right, shift, log);
    }

    fn drag_slots(&self, from: u8, to: u8, log: &mut Logger) {
        let (Some(a), Some(b)) = (slot_center(self.ui, from), slot_center(self.ui, to)) else {
            log.log(format!(
                "ui drag ignored: from {from} / to {to} not in ui={}",
                self.ui.as_str()
            ));
            return;
        };
        log.log(format!(
            "ui drag {} ({}) -> {} ({}) in ui={}",
            from,
            slot_label(self.ui, from),
            to,
            slot_label(self.ui, to),
            self.ui.as_str()
        ));
        self.ui_drag_xy(a, b, log);
    }

    fn take_output(&self, log: &mut Logger) {
        let Some(slot) = self.ui.output_slot() else {
            log.log(format!("ui take ignored: ui={} has no output slot", self.ui.as_str()));
            return;
        };
        self.click_slot(slot, false, true, log);
    }

    fn recipe_cell(&self, index: u8, log: &mut Logger) {
        let Some((x, y)) = recipe_cell_center(index) else {
            log.log(format!("recipe {index} ignored: page-1 cell out of range 1..50"));
            return;
        };
        log.log(format!("recipe cell {index} at client ({x},{y})"));
        self.ui_click_xy(x, y, false, false, log);
    }

    /// Open the recipe book from the current base UI and select a page-1 item
    /// cell. The book is rendered in legacy formspec coordinates; its grid is
    /// fixed at 10x5. Selecting an item shows its recipe; it does not craft.
    fn select_recipe(&mut self, index: u8, log: &mut Logger) {
        if index == 0 {
            return;
        }
        if self.recipe_open {
            self.recipe_cell(index, log);
            return;
        }
        if self.ui == Ui::None && !self.open_ui(Ui::Inventory, log) {
            return;
        }
        let book = match recipe_book_button(self.ui) {
            Some(p) => p,
            None => {
                log.log(format!(
                    "recipe ignored: ui={} has no recipe-book button",
                    self.ui.as_str()
                ));
                return;
            }
        };
        log.log(format!(
            "recipe: opening mcl_craftguide button at client ({},{})",
            book.0, book.1
        ));
        if !self.ui_click_xy(book.0, book.1, false, false, log) {
            return;
        }
        thread::sleep(Duration::from_millis(650));
        self.recipe_open = true;
        self.recipe_cell(index, log);
    }

    /// Handle UI open/close and the one-shot slot verbs. The brain writes a
    /// full state every poll, so each verb fires only when its own field
    /// changes; clear click/recipe/take before repeating the same action.
    fn apply_ui_action(&mut self, a: &Action, log: &mut Logger) {
        if a.ui != self.ui || (a.ui == Ui::None && self.recipe_open) {
            let ok = if a.ui == Ui::None {
                self.close_ui(log)
            } else {
                self.open_ui(a.ui, log)
            };
            if !ok && a.ui != self.ui {
                // Do not run one-shot verbs against a UI that did not open,
                // and consume this line's verbs so they cannot fire later.
                self.consume_ui_verbs(a);
                return;
            }
        }
        if a.ui == Ui::None {
            self.reset_ui_verbs();
            return;
        }
        if self.ui != a.ui {
            self.consume_ui_verbs(a);
            return;
        }

        let drag_new = a.drag && (a.from_slot, a.to_slot) != self.last_drag;
        let recipe_new = a.recipe != 0 && a.recipe != self.last_recipe;
        let take_new = a.take && !self.last_take;
        let click_new = a.click != 0 && click_signature(a) != self.last_click;

        if self.recipe_open {
            if recipe_new {
                self.recipe_cell(a.recipe, log);
            } else if drag_new || take_new || click_new {
                log.log(
                    "ui verb ignored: recipe book is open; write ui:\"none\" first",
                );
            }
        } else if drag_new {
            self.drag_slots(a.from_slot, a.to_slot, log);
        } else if recipe_new {
            self.select_recipe(a.recipe, log);
        } else if take_new {
            self.take_output(log);
        } else if click_new {
            self.click_slot(a.click, a.click_right, a.click_shift, log);
        }

        // Consume the whole line, so a persistent verb cannot fire twice.
        self.consume_ui_verbs(a);
    }

    fn send_button(&self, right: bool, down: bool, log: &mut Logger) {
        let name = if right { "right" } else { "left" };
        let action = if down { "down" } else { "up" };
        match self.buttons {
            ButtonMode::Post => {
                let ok = win::post_mouse_button(self.hwnd, right, down);
                if !ok {
                    log.log(format!("PostMessage mouse {name} {action} failed"));
                    if down {
                        // Fall back to OS input only when the client owns the
                        // foreground, so a stale hwnd cannot click another app.
                        if win::is_foreground(self.hwnd) {
                            win::mouse_button_global(right, true);
                            log.log(format!(
                                "mouse {name} down sent via mouse_event fallback"
                            ));
                        }
                    } else {
                        // Never gate a release on foreground: a fallback down
                        // sent earlier must not stay pressed if focus moved.
                        win::mouse_button_global(right, false);
                    }
                } else if !down {
                    // Belt and braces: the known SDL failure mode is a posted
                    // button-up that never clears the client's internal state.
                    // Always release the OS button too; releases are harmless
                    // when no global down was sent.
                    win::mouse_button_global(right, false);
                }
            }
            ButtonMode::Mouse => {
                if down {
                    if win::is_foreground(self.hwnd) {
                        win::mouse_button_global(right, true);
                    } else {
                        log.log(format!(
                            "mouse {name} {action} skipped: client is not foreground"
                        ));
                    }
                } else {
                    // Always release: if focus was lost while a global button
                    // was down, skipping this would leave the desktop button
                    // stuck pressed.
                    win::mouse_button_global(right, false);
                }
            }
        }
    }

    fn set_button(&mut self, right: bool, down: bool, log: &mut Logger) {
        self.send_button(right, down, log);
    }

    fn apply(&mut self, next: KeyState, log: &mut Logger) {
        for ev in diff(self.applied, next) {
            self.send_event(ev, log);
        }
        self.applied = next;
    }

    fn send_event(&mut self, ev: KeyEvent, log: &mut Logger) {
        match ev.key {
            Key::Dig => {
                self.set_button(false, ev.down, log);
                log.log(format!("button left {}", if ev.down { "down" } else { "up" }));
            }
            Key::Place => {
                self.set_button(true, ev.down, log);
                log.log(format!("button right {}", if ev.down { "down" } else { "up" }));
            }
            Key::Slot(n) => {
                let vk = self.keymap.vk(Key::Slot(n));
                let ok = win::post_key(self.hwnd, vk, true);
                // Long enough for a 30 fps client to see at least one frame
                // with the key down; a 15 ms tap is racy.
                thread::sleep(Duration::from_millis(60));
                let ok2 = win::post_key(self.hwnd, vk, false);
                log.log(format!(
                    "slot {} tap vk=0x{vk:02X} ({})",
                    n,
                    if ok && ok2 { "ok" } else { "post failed" }
                ));
            }
            key => {
                let vk = self.keymap.vk(key);
                let ok = win::post_key(self.hwnd, vk, ev.down);
                log.log(format!(
                    "key {} {} vk=0x{vk:02X}{}",
                    key.label(),
                    if ev.down { "down" } else { "up" },
                    if ok { "" } else { " (post failed)" }
                ));
            }
        }
    }

    /// Re-send all currently held controls. Used after the client regains
    /// foreground, because SDL clears its key state on focus loss.
    fn reapply(&self, state: KeyState, log: &mut Logger) {
        let mut any = false;
        let mut failed = 0u32;
        macro_rules! key {
            ($field:ident, $key:expr) => {
                if state.$field {
                    let vk = self.keymap.vk($key);
                    if !win::post_key(self.hwnd, vk, true) {
                        failed += 1;
                    }
                    any = true;
                }
            };
        }
        key!(forward, Key::Forward);
        key!(back, Key::Back);
        key!(left, Key::Left);
        key!(right, Key::Right);
        key!(jump, Key::Jump);
        key!(sneak, Key::Sneak);
        key!(sprint, Key::Sprint);
        if state.dig {
            self.send_button(false, true, log);
            any = true;
        }
        if state.place {
            self.send_button(true, true, log);
            any = true;
        }
        if any {
            if failed > 0 {
                log.log(format!(
                    "client foreground: re-sent held controls ({failed} key post(s) failed)"
                ));
            } else {
                log.log("client foreground: re-sent held controls");
            }
        }
    }

    /// Best-effort release of every mapped key, both mouse buttons and global
    /// Shift. Does not require foreground and does not log, so it is safe to
    /// call from `Drop` during unwind.
    fn emergency_release(&self) {
        if win::is_window(self.hwnd) {
            for vk in [
                self.keymap.forward,
                self.keymap.back,
                self.keymap.left,
                self.keymap.right,
                self.keymap.jump,
                self.keymap.sneak,
                self.keymap.sprint,
                self.keymap.inventory,
            ] {
                win::post_key(self.hwnd, vk, false);
            }
            for n in 1..=9u8 {
                win::post_key(self.hwnd, self.keymap.vk(Key::Slot(n)), false);
            }
            win::post_mouse_button(self.hwnd, false, false);
            win::post_mouse_button(self.hwnd, true, false);
        }
        // Releases are idempotent and must never be gated on foreground: a
        // global down sent before focus loss would otherwise stay stuck.
        win::mouse_button_global(false, false);
        win::mouse_button_global(true, false);
        win::key_global(VK_SHIFT, false);
    }

    fn release_all(&mut self, log: &mut Logger) {
        let next = KeyState::controls_released(self.applied.slot);
        self.apply(next, log);
        self.emergency_release();
        self.applied = KeyState::controls_released(self.applied.slot);
        log.log("release-all complete");
    }

    /// If focus leaves while a global mouse button is held, release it so it
    /// cannot stay pressed over another window. `reapply` re-presses it when
    /// the client regains foreground and the action is still held.
    fn release_globals_on_focus_loss(&self, log: &mut Logger) {
        if self.applied.dig || self.applied.place {
            win::mouse_button_global(false, false);
            win::mouse_button_global(true, false);
            win::key_global(VK_SHIFT, false);
            log.log("focus lost: released global mouse buttons/Shift");
        }
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        self.emergency_release();
    }
}

/// Accumulate fractional mouse counts across small look deltas so a model
/// emitting e.g. 0.3 counts per action still turns smoothly instead of dropping
/// every sub-half-count step. Counts are clamped to keep hostile/corrupt input
/// from saturating `i32`.
#[derive(Default)]
struct LookAccumulator {
    x: f64,
    y: f64,
}

impl LookAccumulator {
    const LIMIT: f64 = 1_000_000.0;

    fn reset(&mut self) {
        self.x = 0.0;
        self.y = 0.0;
    }

    fn take(&mut self, dx: f64, dy: f64) -> (i32, i32) {
        self.x = (self.x + dx).clamp(-Self::LIMIT, Self::LIMIT);
        self.y = (self.y + dy).clamp(-Self::LIMIT, Self::LIMIT);
        let ix = self.x.round();
        let iy = self.y.round();
        self.x -= ix;
        self.y -= iy;
        (ix as i32, iy as i32)
    }
}

fn action_file_mtime_is_stale(mtime: Option<SystemTime>, stale_ms: u64) -> bool {
    let Some(mtime) = mtime else {
        return false;
    };
    match SystemTime::now().duration_since(mtime) {
        Ok(age) => age > Duration::from_millis(stale_ms),
        Err(_) => false, // future/clock-skewed timestamp: do not reject
    }
}

/// A changed file refreshes the stale timer only when its newest valid line
/// changed, or the file parsed cleanly (a clean rewrite of the same line is a
/// heartbeat). Appending malformed/truncated data after an old valid line must
/// not keep that old action alive past `--stale-ms`.
fn snapshot_refreshes_freshness(
    previous_line_hash: Option<u64>,
    line_hash: u64,
    parse_errors: usize,
) -> bool {
    Some(line_hash) != previous_line_hash || parse_errors == 0
}

fn run_loop(inj: &mut Injector, a: &Args, log: &mut Logger) -> Result<(), String> {
    let mut reader = SnapshotReader::new();
    let mut tracker = StaleTracker::new(a.stale_ms, Instant::now());
    let mut latest: Option<(Action, u64)> = None;
    let mut last_mtime = None;
    let mut last_file_hash: Option<u64> = None;
    let mut last_line_hash: Option<u64> = None;
    let mut have_snapshot = false;
    let mut stale = false;
    let mut last_look_key: Option<(i64, u64)> = None;
    let mut look_acc = LookAccumulator::default();
    let mut missing_logged = false;
    let mut last_warn: Option<Instant> = None;
    let mut last_parse_warn: Option<Instant> = None;
    let mut warned_parse_errors = 0usize;
    let mut was_foreground = win::is_foreground(inj.hwnd);
    let mut next_focus_attempt = Instant::now();
    let period = Duration::from_millis(a.poll_ms.max(1));
    let mut next_tick = Instant::now() + period;

    loop {
        if STOP.load(Ordering::SeqCst) {
            log.log("Ctrl+C / stop requested");
            break;
        }
        if !win::is_window(inj.hwnd) {
            log.log("client window disappeared");
            break;
        }

        let now = Instant::now();
        let mut fresh = false;

        match reader.read(&a.actions) {
            Ok(snap) => {
                if missing_logged {
                    log.log("action file is readable again");
                    missing_logged = false;
                }
                let changed = !have_snapshot
                    || snap.mtime != last_mtime
                    || Some(snap.file_hash) != last_file_hash;
                if changed {
                    let first = !have_snapshot;
                    have_snapshot = true;
                    last_mtime = snap.mtime;
                    last_file_hash = Some(snap.file_hash);
                    if let Some(action) = snap.action {
                        let line_hash = snap.line_hash.unwrap_or(0);
                        let refreshes = snapshot_refreshes_freshness(
                            last_line_hash,
                            line_hash,
                            snap.parse_errors,
                        );
                        latest = Some((action, line_hash));
                        last_line_hash = Some(line_hash);
                        if first && action_file_mtime_is_stale(snap.mtime, a.stale_ms) {
                            // Do not act on an action file left over from an
                            // earlier run; wait until the host rewrites it.
                            stale = true;
                            look_acc.reset();
                            log.log(format!(
                                "action file is older than {} ms at startup; releasing controls until it is rewritten",
                                a.stale_ms
                            ));
                        } else if refreshes {
                            fresh = true;
                        }
                    }
                } else if latest.is_none() {
                    if let Some(action) = snap.action {
                        latest = Some((action, snap.line_hash.unwrap_or(0)));
                    }
                }
                if snap.parse_errors == 0 {
                    warned_parse_errors = 0;
                } else if snap.parse_errors != warned_parse_errors
                    && last_parse_warn
                        .map_or(true, |t| now.duration_since(t) > Duration::from_secs(2))
                {
                    last_parse_warn = Some(now);
                    warned_parse_errors = snap.parse_errors;
                    log.log(format!(
                        "warning: {} malformed action line(s) ignored; latest valid line wins",
                        snap.parse_errors
                    ));
                }
            }
            Err(e) => {
                if !missing_logged {
                    log.log(format!(
                        "action file unavailable ({e}); releasing controls until it returns"
                    ));
                    missing_logged = true;
                }
                latest = None;
                have_snapshot = false;
                last_mtime = None;
                last_file_hash = None;
                last_line_hash = None;
                stale = true;
                look_acc.reset();
            }
        }

        if fresh {
            tracker.mark_fresh(now);
            if stale {
                log.log("action file fresh again");
                stale = false;
            }
        } else if !stale && tracker.is_stale(now) {
            stale = true;
            look_acc.reset();
            log.log(format!(
                "action file stale > {} ms; releasing movement/buttons",
                a.stale_ms
            ));
        }

        let mut focused = win::is_foreground(inj.hwnd);
        if a.focus && !focused && now >= next_focus_attempt {
            next_focus_attempt = now + Duration::from_secs(1);
            if win::focus_window(inj.hwnd, 100) {
                log.log("focus acquired (--focus)");
                focused = true;
            }
        }
        if was_foreground && !focused {
            inj.release_globals_on_focus_loss(log);
        }

        let desired = match latest {
            Some((action, _)) if !stale => {
                let ui_active =
                    action.ui != Ui::None || inj.ui != Ui::None || inj.recipe_open;
                if ui_active {
                    KeyState::controls_released(inj.applied.slot)
                } else {
                    KeyState::from_action_keep_slot(&action, inj.applied.slot)
                }
            }
            _ => KeyState::controls_released(inj.applied.slot),
        };
        inj.apply(desired, log);

        if !stale {
            if let Some((action, _)) = latest {
                inj.apply_ui_action(&action, log);
            }
        }
        let ui_active = inj.ui != Ui::None || inj.recipe_open;

        if focused && !was_foreground {
            inj.reapply(desired, log);
        }
        was_foreground = focused;

        if !a.no_look && !stale {
            if let Some((action, line_hash)) = latest {
                let look_key = (action.seq, line_hash);
                if last_look_key != Some(look_key) {
                    last_look_key = Some(look_key);
                    if ui_active {
                        // The formspec owns the mouse; do not rotate the
                        // camera behind it or carry counts over.
                        look_acc.reset();
                    } else if action.dyaw != 0.0 || action.dpitch != 0.0 {
                        if focused {
                            // Luanti: camera_yaw -= dx * sensitivity (degrees),
                            // camera_pitch += dy * sensitivity (degrees).
                            // Server yaw/pitch are the same angles in radians.
                            let (dx, dy) = look_acc.take(
                                -(action.dyaw as f64) * a.look_scale,
                                action.dpitch as f64 * a.look_scale,
                            );
                            if dx != 0 || dy != 0 {
                                win::mouse_move(dx, dy);
                                log.log(format!(
                                    "look dx={dx} dy={dy} (dyaw={:.4} dpitch={:.4} rad, scale={:.2})",
                                    action.dyaw, action.dpitch, a.look_scale
                                ));
                            }
                        } else {
                            look_acc.reset();
                            if last_warn.map_or(true, |t| now.duration_since(t) > Duration::from_secs(2))
                            {
                                last_warn = Some(now);
                                log.log(
                                    "look skipped: client is not foreground; mouse look needs focus \
                                     (use --focus or focus the window)",
                                );
                            }
                        }
                    }
                }
            }
        }

        let end_now = Instant::now();
        if next_tick > end_now {
            thread::sleep(next_tick - end_now);
            next_tick += period;
        } else {
            next_tick = end_now + period;
        }
    }
    Ok(())
}

fn run(a: Args) -> Result<(), String> {
    let _ = win::enable_dpi_awareness();
    let mut log = Logger::new(a.log.as_deref())?;
    log.log(format!(
        "ferncove-player {} starting; actions={} poll={}ms stale={}ms buttons={:?} look_scale={:.2}",
        env!("CARGO_PKG_VERSION"),
        a.actions.display(),
        a.poll_ms,
        a.stale_ms,
        a.buttons,
        a.look_scale
    ));

    if a.discover {
        let t = resolve_target(&a, &mut log)?;
        {
            let mut out = io::stdout().lock();
            let _ = writeln!(out, "{}", t.description);
        }
        return Ok(());
    }

    // Install the handler before focus attempts/slot taps so Ctrl+C during
    // startup still runs the normal release-all path.
    if win::install_ctrl_handler(ctrl_handler) {
        log.log("Ctrl+C handler installed");
    } else {
        log.log("warning: could not install Ctrl+C handler");
    }

    let target = resolve_target(&a, &mut log)?;
    log.log(format!("target: {}", target.description));

    if a.focus {
        let ok = win::focus_window(target.hwnd, 1000);
        log.log(format!(
            "focus request: {}",
            if ok { "client is foreground" } else { "FAILED (look will be skipped)" }
        ));
    } else {
        log.log(format!(
            "client foreground at start: {}",
            if win::is_foreground(target.hwnd) { "yes" } else { "no (look needs --focus)" }
        ));
    }

    let hint_slot = {
        // Select slot 1 on startup so the client has a known hotbar selection.
        // The first action line usually repeats slot 1, which is then a no-op.
        let mut s = KeyState::controls_released(0);
        s.slot = 1;
        s
    };
    let mut inj = Injector::new(target.hwnd, a.keymap, a.buttons, hint_slot);
    // Actually tap slot 1 at startup (applied state claims it already, so send
    // the tap explicitly).
    let vk1 = a.keymap.vk(Key::Slot(1));
    let ok = win::post_key(target.hwnd, vk1, true);
    thread::sleep(Duration::from_millis(60));
    let ok2 = win::post_key(target.hwnd, vk1, false);
    log.log(format!(
        "initial slot 1 tap vk=0x{vk1:02X} ({})",
        if ok && ok2 { "ok" } else { "post failed" }
    ));

    let result = run_loop(&mut inj, &a, &mut log);
    // Release held controls first (priority on Ctrl+C/window loss), then close
    // any open formspec only if the window still exists.
    inj.release_all(&mut log);
    if win::is_window(target.hwnd) {
        let _ = inj.close_ui(&mut log);
    }
    result
}

fn main() {
    let args = match parse_args(env::args().skip(1)) {
        Ok(Some(a)) => a,
        Ok(None) => return,
        Err(e) => {
            eprintln!("error: {e}");
            eprintln!();
            eprintln!("{USAGE}");
            process::exit(2);
        }
    };
    if let Err(e) = run(args) {
        eprintln!("error: {e}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args_of(items: &[&str]) -> Result<Option<Args>, String> {
        parse_args(items.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_required_and_defaults() {
        let a = args_of(&["--actions", "a.jsonl"]).unwrap().unwrap();
        assert_eq!(a.actions, PathBuf::from("a.jsonl"));
        assert_eq!(a.process_name, "luanti.exe");
        assert_eq!(a.poll_ms, 10);
        assert_eq!(a.stale_ms, 500);
        assert_eq!(a.buttons, ButtonMode::Post);
    }

    #[test]
    fn parses_hwnd_decimal_and_hex() {
        let a = args_of(&["--actions", "a", "--hwnd", "12345"]).unwrap().unwrap();
        assert_eq!(a.hwnd, Some(12345));
        let a = args_of(&["--actions", "a", "--hwnd", "0x3039"]).unwrap().unwrap();
        assert_eq!(a.hwnd, Some(12345));
    }

    #[test]
    fn parses_key_overrides() {
        let a = args_of(&[
            "--actions",
            "a",
            "--key-forward",
            "0x5A",
            "--key-sprint",
            "16",
            "--key-inventory",
            "9",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(a.keymap.forward, 0x5A);
        assert_eq!(a.keymap.sprint, 16);
        assert_eq!(a.keymap.inventory, 9);
    }

    #[test]
    fn rejects_missing_actions_and_bad_values() {
        assert!(args_of(&[]).is_err());
        assert!(args_of(&["--actions", "a", "--buttons", "both"]).is_err());
        assert!(args_of(&["--actions", "a", "--look-scale", "0"]).is_err());
        assert!(args_of(&["--actions", "a", "--look-scale", "nan"]).is_err());
        assert!(args_of(&["--actions", "a", "--look-scale", "inf"]).is_err());
        assert!(args_of(&["--actions", "a", "--key-forward", "0"]).is_err());
        assert!(args_of(&["--actions", "a", "--key-forward", "256"]).is_err());
        assert!(args_of(&["--actions", "a", "--poll-ms", "0"]).is_err());
        assert!(args_of(&["--actions", "a", "--stale-ms", "0"]).is_err());
        assert!(args_of(&["--actions", "a", "--pid", "0"]).is_err());
        assert!(args_of(&["--actions", "a", "--pid", "-1"]).is_err());
        assert!(args_of(&["--actions", "a", "--key-slot-base", "0xF8"]).is_err());
        assert!(args_of(&["--actions", "a", "--key-slot-base", "0xF7"]).is_ok());
        assert!(args_of(&["--actions", "a", "--actions"]).is_err());
        assert!(args_of(&["--actions", "a", "--bogus"]).is_err());
    }

    #[test]
    fn discover_does_not_require_actions() {
        let a = args_of(&["--discover"]).unwrap().unwrap();
        assert!(a.discover);
    }

    #[test]
    fn click_signature_includes_button_and_shift() {
        let mut a = Action {
            click: 11,
            ..Default::default()
        };
        let base = click_signature(&a);
        assert_eq!(base, (11, false, false));
        a.click_right = true;
        assert_ne!(click_signature(&a), base);
        a.click_right = false;
        a.click_shift = true;
        assert_ne!(click_signature(&a), base);
        a.click = 0;
        assert_eq!(click_signature(&a), (0, false, false));
    }

    #[test]
    fn look_accumulator_preserves_fractional_counts() {
        let mut acc = LookAccumulator::default();
        assert_eq!(acc.take(0.4, -0.4), (0, 0));
        assert_eq!(acc.take(0.4, -0.4), (1, -1));
        assert_eq!(acc.take(0.4, -0.4), (0, 0));
        acc.reset();
        assert_eq!(acc.take(0.0, 0.0), (0, 0));
        let (dx, dy) = acc.take(1.0e12, -1.0e12);
        assert_eq!(
            (dx, dy),
            (
                LookAccumulator::LIMIT as i32,
                -(LookAccumulator::LIMIT as i32)
            )
        );
    }

    #[test]
    fn startup_mtime_staleness_check() {
        let now = SystemTime::now();
        assert!(!action_file_mtime_is_stale(None, 500));
        assert!(!action_file_mtime_is_stale(
            Some(now - Duration::from_millis(100)),
            500
        ));
        assert!(action_file_mtime_is_stale(
            Some(now - Duration::from_millis(600)),
            500
        ));
        assert!(!action_file_mtime_is_stale(
            Some(now + Duration::from_secs(5)),
            500
        ));
    }

    #[test]
    fn malformed_tail_does_not_refresh_stale_timer() {
        // First valid line always refreshes.
        assert!(snapshot_refreshes_freshness(None, 7, 0));
        // Same valid line re-read cleanly is a heartbeat.
        assert!(snapshot_refreshes_freshness(Some(7), 7, 0));
        // Same old valid line with a malformed/truncated tail is not fresh.
        assert!(!snapshot_refreshes_freshness(Some(7), 7, 1));
        // A newer valid line refreshes even if other lines are malformed.
        assert!(snapshot_refreshes_freshness(Some(7), 8, 1));
    }
}
