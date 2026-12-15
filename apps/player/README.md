# Ferncove Player

Standalone Win32 action injector for a stock Luanti client. It reads a JSONL
action file written by the AI host (for example a live model policy or a test
stream), injects keyboard/mouse transitions into one Luanti window, and releases
held controls when the action file goes stale (default 500 ms), on focus loss,
on window loss, or on Ctrl+C/exit. It does not link to training software and
does not use the GPU. It has no crates.io dependencies.

## Requirements

- Windows 10/11 x64.
- Stock Luanti 5.18.1 / Mineclonia 0.124.1. The UI slot coordinate tables assume
  a **640x480 client area** with `gui_scaling=1.0` and `hud_scaling=1.0` (see
  `scripts/client.conf`). UI clicks/drags are skipped with a warning if the live
  client area differs.
- Only one game input injector per interactive desktop/account. It moves the
  real cursor and sends OS-level mouse/keyboard input.

## Build and test

```powershell
cd apps\player
cargo build --release
cargo test --release -- --test-threads=1
```

The binary is `target\release\ferncove-player.exe`. This is a binary-only crate
(no `--lib` target); use `cargo test --release`. The ignored microbenchmark can
be run with `cargo test --release -- --ignored --nocapture --test-threads=1`.

## Usage

```powershell
.\target\release\ferncove-player.exe --actions <path> [options]
.\target\release\ferncove-player.exe --actions <path> --process-name luanti.exe --buttons mouse --focus
.\target\release\ferncove-player.exe --discover
```

`--actions` is required unless `--discover` is given. Run
`ferncove-player.exe --help` for the full action-file schema (movement, look
deltas, buttons, slot, and inventory/craft/chest/furnace UI actions), key
overrides, and look-scale settings. `--version` prints the version.

Defaults: `--process-name luanti.exe`, `--poll-ms 10`, `--stale-ms 500`,
`--buttons post`, `--look-scale 253.2` (measured on Windows 11 with Luanti
`mouse_sensitivity=0.2`; `286.4789` is the nominal no-acceleration value).
For the stock Luanti client, `--buttons mouse --focus` is the tested path for
dig/place and mouse look. Mouse look, UI clicks, and `--buttons mouse` require
the client to be foreground; `--focus` retries acquiring the foreground.

The action file must be rewritten (or its mtime refreshed) at least every
`--stale-ms` milliseconds even while holding a key. `slot` is `1..9`; `0` or an
omitted field keeps the current selection. `dyaw`/`dpitch` are applied once per
new `(seq, line content)` pair. UI one-shot verbs (`click`, `drag`, `recipe`,
`take`) fire when their signature changes; clear a field before repeating the
same action. `click_button` and `click_shift` are part of the click signature.
The recipe book is terminal: write `ui:"none"` before other UI verbs.

## Safety behavior

- **Stale watchdog:** controls are released if the action file is missing, stops
  being refreshed past `--stale-ms`, or contains only malformed/truncated writes
  after the last valid line. A pre-existing action file older than `--stale-ms`
  at startup is not acted on until it is rewritten.
- **Focus loss:** global mouse buttons/Shift are released when the client loses
  foreground, so a held click cannot stay pressed over another window. Mouse
  look is skipped (and logged, rate-limited) while unfocused rather than faked.
- **Errors and exit:** Ctrl+C, window loss, normal exit, and panics unwind
  through a release guard that posts key/button ups for every mapped control and
  releases OS mouse buttons/Shift. Held controls are released before any
  formspec is closed on exit.
- **UI state:** a skipped/failed UI open does not commit believed UI state, and
  Escape is only sent for a UI the injector believes is open. UI click/drag
  coordinates are refused unless the client area is 640x480.
- **Logging:** logs go to stdout and optionally `--log <path>`. A closed stdout
  pipe does not crash the loop. Logs include the action path and window titles;
  review them before sharing.

## Launcher script

`scripts/start-bot-client.ps1` starts a stock client and (optionally) the
injector together. It resolves relative paths before starting children, waits
for `[Multiplayer]` in the title, and cleans up the client/injector on failure.
Parameters: `-Port`, `-Name`, `-Luanti` (or `FERNCOVE_LUANTI`), `-Config`,
`-LogFile`, `-InjectorPath`, `-Actions`, `-InjectorLog`, `-ButtonMode`
(`post|mouse`, default `mouse`), `-Focus`, `-NoInjector`, `-NoWaitInGame`.
Pass `-Config` / `-LogFile` as needed; set `path_user`/`path_cache` in the
client config if the stock client must not write to the default Luanti user
directory.

The detailed measured UI slot tables are documented above in this guide.
