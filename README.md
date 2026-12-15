# Ferncove

**Learn from play.**

Ferncove is an open-source, local-first toolkit for recording real human play in
Luanti (Mineclonia), reviewing and validating contributed gameplay, and letting
AI players join servers.

Ferncove is derived from the **MiniAGI** project; credit and thanks to MiniAGI
and its contributors. Ferncove is MIT-licensed (see [`LICENSE`](LICENSE)); the
bundled Luanti engine and Mineclonia content keep their upstream licenses (see
[`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md)).

> **Status:** Windows x64 release candidate. The Ferncove Trainer and Studio
> components are not part of this public repository for now.

## Components

| Component | Binary | What it does |
|---|---|---|
| **Ferncove Recorder** | `ferncove-recorder.exe` | Portable local recorder. Contributors unzip, play, stop, and optionally export a sanitized bundle. No account, telemetry, or upload. |
| **Ferncove Review** | `ferncove-review.exe` | Local desktop/CLI reviewer for contributor bundles: integrity and hash verification, independent take validation, leak/duplicate checks, coarse semantic preview, and a local decision ledger. |
| **Ferncove Player** | `ferncove-player.exe` | Standalone Win32 action injector for a stock Luanti client. |
| **Ferncove Relay** | `ferncove-relay.exe` + `ferncove_observer` mod | Observation-only remote relay: a server mod posts the observed player state outbound over HTTPS; the AI host long-polls it. Actions never traverse the relay. |

## Quick start (release builds)

1. **Record:** extract `Ferncove-Recorder-0.1.0.zip` as one folder, run
   `ferncove-recorder.exe`, agree to the one-page data grant, play, then stop
   and optionally export a `.zip` bundle.
2. **Review:** run `ferncove-review.exe` (GUI) or
   `ferncove-review.exe scan <bundle.zip> --json` (CLI). Review never uploads
   and never modifies the source bundle.
3. **Remote play (optional):** run `ferncove-relay.exe serve ...`, create a
   stream, install the server mod pack on a Luanti server, and run
   `ferncove-relay.exe join` / `observe` on the AI host. See
   [`docs/REMOTE.md`](docs/REMOTE.md).
4. **Inject actions:** `ferncove-player.exe --actions <path>` drives a stock
   Luanti client from the AI host's JSONL action file.

## Repository layout

```text
ferncove/
  apps/
    recorder/  Rust/eframe local recorder, Luanti mods and staging script
    reviewer/  Rust/eframe reviewer GUI + CLI
    player/    Rust Win32 action injector
    relay/     Rust observation relay, observer mod, server-pack staging
  docs/        architecture, data/review, remote relay, building/releasing
  scripts/     local release packaging helper
  .github/workflows/  CI and release-draft workflows
```

## Build from source (Windows)

Prerequisites: Rust stable (MSVC toolchain) and Visual Studio Build Tools. Each
app is its own Cargo package:

```powershell
cd apps\recorder; cargo build --release   # -> target\release\ferncove-recorder.exe
cd apps\reviewer; cargo build --release   # -> target\release\ferncove-review.exe
cd apps\player;   cargo build --release   # -> target\release\ferncove-player.exe
cd apps\relay;    cargo build --release   # -> target\release\ferncove-relay.exe
```

Environment variables accept the `FERNCOVE_*` names first and fall back to
legacy `MINIAGI_*` names where they existed. Internal mod IDs
(`miniagi_agent`, `miniagi_bridge`, `miniagi_recorder`, `miniagi_collector`),
control directories, settings keys, schema numbers and legacy bundle formats
are kept unchanged for compatibility with existing worlds and takes.

See [`docs/BUILDING.md`](docs/BUILDING.md) for tests and staging details.

## Data, privacy and licensing

- **Code, mods, docs and assets:** MIT (see `LICENSE`). Derived from MiniAGI.
- **Exported gameplay data:** offered by the contributor under the Ferncove
  Data Grant (`apps/recorder/assets/DATA_GRANT.txt`), separate from MIT. Legacy
  bundles exported by the earlier MiniAGI Collector keep their original
  `MiniAGI-Data-Grant-1` text and hashes; Ferncove Review accepts both formats.
- **No hidden collection:** the Recorder is local-only and V1 never uploads.
  Bundles exclude the world save, logs, chat, notes, display name and player
  alias; exported shards are sanitized row by row. The reviewer independently
  checks hashes, validation, leaks and duplicates.
- **Bundled third-party software:** Luanti 5.18.1 (LGPL-2.1-or-later) and
  Mineclonia 0.124.1 (GPL-3.0) keep their own licenses and notices. See
  `THIRD-PARTY-NOTICES.md` and the Recorder release's `licenses/` folder.

## Documentation

- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — components and observation/action contract
- [`docs/DATA.md`](docs/DATA.md) — bundle formats, privacy redactions and review flow
- [`docs/REMOTE.md`](docs/REMOTE.md) — observation relay runbook and server pack
- [`docs/BUILDING.md`](docs/BUILDING.md) — build, test and staging notes
- [`docs/RELEASING.md`](docs/RELEASING.md) — local release packaging and checksums
- App guides: [`apps/recorder/README.md`](apps/recorder/README.md),
  [`apps/reviewer/README.md`](apps/reviewer/README.md),
  [`apps/relay/README.md`](apps/relay/README.md),
  [`apps/player/README.md`](apps/player/README.md)
