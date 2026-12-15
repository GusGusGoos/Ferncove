# Architecture

Ferncove is a suite of small, independent Windows tools around one shared
game-observation contract. The public repository contains the Recorder, Review,
Player and Relay components; the Ferncove Trainer and Studio components are not
part of this public repository.

## Data flow

```text
human play (Luanti + Mineclonia)
        │  local server + client (Recorder)
        ▼
raw take (20 Hz rows, 5 Hz view/voxel frames)
        │  optional export (sanitize rows, hash everything)
        ▼
Ferncove bundle (.zip)  ──►  Ferncove Review (local scan, preview, ledger)
        │
        ▼
external AI host (not part of this repository)
        │  JSONL action file
        ▼
Ferncove Player (Win32 injection) ──► stock Luanti client

remote server: Luanti + miniagi_bridge + ferncove_observer ──HTTPS POST──►
Ferncove Relay ◄──long-poll HTTPS── ferncove-relay observe ──► <run>/state.json
```

Actions never go through the relay. The Recorder never uploads.

## Observation and action contract

The contract is frozen across Recorder, Review and Player:

- **Eye view:** 48×27 semantic depth cells, 120°×90° field of view, 64-block
  range, 5 Hz, encoded as `rle2_v1` RLE (`id_runs`, `dist_runs`). Cell codes
  0 = miss, 1..25 = block categories, 26+ = entity slots. This is a coarse
  semantic block view, **not** a screenshot or video.
- **Cube sample:** 16×16×16 block sample encoded as palette RLE at 5 Hz.
- **State:** player state at 20 Hz (position, velocity, look, controls, health,
  hunger, breath, XP, hotbar/inventory, target, time).
- **Action heads (5):** movement (5), yaw (9), pitch (5), buttons (5 bits),
  hotbar slot (10). Actions are derived from controls/look deltas and checked
  for agreement by validation.
- **Schema numbers:** take/row schema 2, bridge schema 2, collector protocol 1,
  bundle version 1.

## Applications

- **Recorder** (`apps/recorder`): Rust/eframe app; starts a local Luanti server
  and stock client, records one continuous human take, runs the bundled dataset
  validator, and exports a sanitized bundle. Data root
  `%LOCALAPPDATA%\Ferncove\Recorder`; exports default to
  `Documents\Ferncove Contributions`.
- **Review** (`apps/reviewer`): Rust/eframe GUI + CLI. Opens ZIPs read-only into
  a transient cache, verifies manifest/hashes, independently validates rows,
  scans for leaks/duplicates, renders semantic previews, and records decisions
  in a local ledger. Accept-copy is single-use under the state directory.
- **Player** (`apps/player`): standalone Win32 injector for a stock Luanti
  client; consumes JSONL actions and injects key/mouse transitions.
- **Relay** (`apps/relay`): observation-only Rust server + CLI client + Luanti
  observer mod; see `docs/REMOTE.md`.

## Compatibility names

The following identifiers intentionally keep their `miniagi*` spelling so
existing worlds, recordings and settings keep working:

- Luanti mod IDs: `miniagi_agent`, `miniagi_bridge`, `miniagi_recorder`,
  `miniagi_collector`; the remote observer mod is `ferncove_observer`.
- World control directory `miniagi_collector`; bridge directory `miniagi_bridge`.
- Settings keys `miniagi_bridge.*`, `miniagi.recorder.*`, `miniagi.*`.
- Legacy bundle format `miniagi-collector-bundle` / `MiniAGI-Data-Grant-1`
  (read-only compatibility).
- Environment variables use `FERNCOVE_*` with `MINIAGI_*` fallbacks.
