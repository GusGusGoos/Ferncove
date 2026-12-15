# Architecture

Ferncove is a suite of small, independent Windows tools around one shared
game-observation contract. This public repository contains the Recorder, Review,
Player and Relay components, plus the Luanti mods, docs, scripts, CI workflows
and small synthetic test fixtures. The Ferncove Trainer and Studio components
(training, evaluation, model packs and the Studio front-end) are not part of
this public repository yet.

## Public repository vs local/private data

The public repository does **not** contain gameplay datasets, raw takes,
exported bundles, accepted copies, training runs, checkpoints, reference
weights, release archives or credentials. Future high-quality gameplay datasets
will be hosted externally (for example Google Drive) once the training software
is public; no gameplay datasets are stored in GitHub. See
[`DATASETS.md`](DATASETS.md) for the full policy and integrity/consent
expectations.

Only the optional Relay tooling (observer mod, relay CLI client and relay
server) uses network connections, for observation traffic to the configured
relay over HTTPS (loopback HTTP only by explicit development opt-in).
Recorder, Review and Player have no network client. Actions never go through the
relay, and the Recorder never uploads.

## Data flow

```text
human play (Luanti + Mineclonia)
        |  local server + stock client (Recorder)
        v
raw take (20 Hz rows, 5 Hz view/voxel frames)  -- stays local, never modified by Review
        |  optional export after consent (sanitize rows, hash everything)
        v
Ferncove bundle (.zip + .sha256)  -->  Ferncove Review (local scan, preview, ledger)
        |                                      |
        |                                      +--> accept copy (ZIP preserved) / folder copy
        |                                      +--> reject / follow-up / pending (kept out)
        v                                      v
                                 flat take directory (meta.json + *.jsonl shards; no ZIP input)
                                           |
                                           v
                      future external dataset hosting / training tooling
                                           |
                                           v
                                 model pack (optional external share)
                                           |
                        +------------------+------------------+
                        v                                     v
          player run --policy model                  other AI hosts
          --> Ferncove Player --> stock Luanti client

optional remote observation (one-way, actions never traverse):
remote Luanti + miniagi_bridge + ferncove_observer --HTTPS POST-->
    Ferncove Relay <--long-poll HTTPS-- ferncove-relay observe --> <run>/state.json
```

Every network/data-sharing decision is explicit: bundles are exported only
after consent, Review never uploads, datasets/checkpoints stay on local disk or
the future external dataset host, and remote observation requires the owner's
relay and participant consent (see [`REMOTE.md`](REMOTE.md)).

## Observation and action contract

The contract is frozen across Recorder, Review and Player (and will be consumed
unchanged by the training tooling):

- **Eye view:** 48×27 semantic depth cells, 120°×90° field of view, 64-block
  range, 5 Hz, encoded as `rle2_v1` RLE (`id_runs`, `dist_runs`). Cell codes
  0 = miss, 1..25 = block categories, 26+ = entity slots. This is a coarse
  semantic block view, **not** a screenshot or video.
- **Cube sample:** 16×16×16 block sample encoded as palette RLE at 5 Hz.
- **State:** player state at 20 Hz (position, velocity, look, controls, health,
  hunger, breath, XP, hotbar/inventory, target, time).
- **Action heads (5):** movement (5), yaw (9), pitch (5), buttons (5 bits),
  hotbar slot (10). Actions are derived from controls/look deltas and checked
  for agreement by validation (`aux1` and `sprint` are equivalent sprint
  controls).
- **Schema numbers:** take/row schema 2, bridge schema 2, collector protocol 1,
  bundle version 1.

## Applications

- **Recorder** (`apps/recorder`): Rust/eframe app; starts a local Luanti server
  and stock client, records one continuous human take, runs the bundled dataset
  validator (`tools\ferncove.exe dataset check`), and - after explicit consent -
  exports a sanitized bundle plus `.zip.sha256`. Data root
  `%LOCALAPPDATA%\Ferncove\Recorder`; exports default to
  `Documents\Ferncove Contributions`. No upload code.
- **Review** (`apps/reviewer`): Rust/eframe GUI + CLI. Opens ZIPs/folders
  read-only into a transient cache, verifies manifest/hashes/consent/privacy
  declarations, independently validates schema-2 rows and view/vox16 data,
  scans all bundle files for leaks, checks exact duplicates/group conflicts in a
  local ledger (rejected entries are ignored), computes advisory WARN-only
  gameplay-quality signals, renders coarse semantic previews and action stats,
  and records decisions. Accepted copies are optional and single-use under
  `%LOCALAPPDATA%\Ferncove\Review\accepted\<bundle_id>\`. Manual gameplay
  review remains a human task; see [`REVIEWER.md`](REVIEWER.md).
- **Player** (`apps/player`): standalone Win32 injector for a stock Luanti
  client; consumes JSONL actions and injects key/mouse transitions, releasing
  held controls when the action stream goes stale. No GPU/network code.
- **Relay** (`apps/relay`): observation-only Rust HTTP/TLS server + CLI client
  + Luanti observer mod (`ferncove_observer`); keeps recent observations in
  memory only and mirrors the latest snapshot to `<run>/state.json`. See
  [`REMOTE.md`](REMOTE.md).

## Privacy and network posture (summary)

| Component | Network behavior |
|---|---|
| Recorder | Offline. Only a loopback UDP bind is used to pick a local Luanti server port. No upload/account/telemetry. |
| Review | Offline only. No network code. Writes only under its local state folder. |
| Player | Offline only. Local Win32 input injection. |
| Relay tooling (server, CLI, observer mod) | Only networked pieces. Observer mod POSTs observations to the configured relay URL (HTTPS required by the mod); relay CLI joins/long-polls over HTTPS; relay persists token/stream metadata hashes but not observation bodies. TLS mandatory off loopback. |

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
