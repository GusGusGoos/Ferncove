# Ferncove

**Learn from play.**

Ferncove is an open-source, local-first toolkit for Windows that records real
human play in the free Luanti block game (with the Mineclonia game) and lets a
human reviewer check, preview and keep only clean gameplay takes. Nothing is
uploaded automatically: you decide what to export or share.

Ferncove is derived from the **MiniAGI** project; credit and thanks to MiniAGI
and its contributors. Ferncove is MIT-licensed (see [`LICENSE`](LICENSE)); the
bundled Luanti engine and Mineclonia content keep their upstream licenses (see
[`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md)).

> **Status:** Windows x64 release candidate (version 0.1.0). The Ferncove
> Trainer and Studio components (the training and model-building apps) are not
> part of this public repository yet. This repository provides Recorder, Review,
> Player and Relay. Releases are portable ZIP folders, not installers, and
> binaries are not code-signed yet.

**No gameplay datasets are stored in this GitHub repository.** The repository
contains the tools, mods, docs, tests and small synthetic test fixtures only.
Future high-quality gameplay datasets will be hosted externally (for example on
Google Drive) once the training software is public; no official dataset link
exists yet. See [`docs/DATASETS.md`](docs/DATASETS.md).

## What each piece does

| Component | What it does |
|---|---|
| **Ferncove Recorder** (`ferncove-recorder.exe`) | A local-only Windows app that starts the bundled Luanti + Mineclonia game, records one human play session as a "take", validates it, and - only after you agree to the data grant - optionally exports a sanitized `.zip` bundle with no account, telemetry or upload. |
| **Ferncove Review** (`ferncove-review.exe`) | A local-only Windows app and command-line tool that safely opens a bundle, verifies its hashes and rows, scans for privacy leaks and exact duplicates in its local ledger, shows advisory gameplay-quality alerts (never blockers), a coarse semantic preview and action statistics, and records your accept, reject, follow-up or pending decision. |
| **Ferncove Player** (`ferncove-player.exe`) | A small standalone helper that sends recorded or AI-chosen key and mouse actions to a normal Luanti window and releases held controls if the action stream goes stale. |
| **Ferncove Relay** (`ferncove-relay.exe` + `ferncove_observer` mod) | An optional, observation-only bridge that lets an AI host watch a player on a remote Luanti server: the server mod posts game observations outbound over HTTPS, the relay keeps only recent snapshots in memory, and actions never travel through it. |

Who does what: **contributors** use **Recorder**, **reviewers** use **Review**,
and **server owners or remote-play experimenters** use **Relay** and **Player**.
The training and model-building tools are not in this public repository yet.

## Quick start

Release ZIPs are published on the project's GitHub Releases page (they are not
stored in the source repository). Unzip a release ZIP into its own folder and
run the `.exe` inside. Binaries are not code-signed yet, so Windows SmartScreen
may warn; check the release's `SHA256SUMS.txt` before running.

1. **Record (contributor).** Unzip `Ferncove-Recorder-0.1.0.zip` as one folder,
   run `ferncove-recorder.exe`, read the one-page data grant, and tick the
   consent box if you want to export (it is off by default). Play, then stop
   (press `F8` or use the app button). Your raw take stays on your PC. If you
   agreed, export a sanitized `.zip` bundle (written with a sibling `.sha256`).
   Exports default to `Documents\Ferncove Contributions`.

2. **Review a bundle.** Unzip `Ferncove-Review-0.1.0-windows-x64.zip` and run
   `ferncove-review.exe`. Click **Open bundle ZIP...**, read the result
   (`READY TO ACCEPT` or `BLOCKED` and the checks), look at the preview and
   action statistics, optionally add a note, tags and a future `train`/`eval`
   group, then choose **Accept**, **Reject**, **Needs follow-up** or **Pending**.
   Tick **Copy original to accepted/** if you want a protected copy of an
   accepted bundle. Review never uploads and never modifies the original
   bundle. From a terminal you can also run
   `.\ferncove-review.exe scan .\my-bundle.zip --json`.
   Full plain-language walkthrough: [`docs/REVIEWER.md`](docs/REVIEWER.md).

3. **Keep only clean gameplay.** Review's automated checks are a decision aid,
   not a quality certificate. Before accepting, follow the manual checklist in
   [`docs/REVIEWER.md`](docs/REVIEWER.md): check for AFK/idle stretches,
   intentional or repeated deaths, macros/robotic loops, random flailing,
   copied or reused takes, and anything else that would pollute a dataset.
   When in doubt, choose **Reject**, **Needs follow-up** or **Pending** with a
   clear note instead of accepting.

4. **Remote play (optional, advanced).** Run `ferncove-relay.exe serve ...` on
   a host you control, create a stream, install the server pack on a Luanti
   server (with the server owner's and players' consent), and run `join` /
   `observe` on the AI host. See [`docs/REMOTE.md`](docs/REMOTE.md). Remote play
   has been tested on loopback only so far.

5. **Inject actions (optional).** `ferncove-player.exe --actions <path>` drives
   a stock Luanti client from an action file produced by your own AI host. See
   [`apps/player/README.md`](apps/player/README.md).

## How the loop works

```text
Record (human plays)  ->  raw take (local only)
      -> optional export: sanitized bundle .zip + .zip.sha256
      -> Review (local checks + human review + decision)
      -> accepted copy / clean take folders
      -> future: dataset check, split, Train / Evaluate (Trainer/Studio, not public yet)
      -> future: model pack -> Player / Relay (available now for action/observation)
```

- **Reject**, **follow-up** and **pending** bundles stay out of the accepted
  set. Only accepted, reviewed takes should be used.
- **Review's automated checks are a decision aid, not a quality certification.**
  Review shows advisory WARN-only heuristics for frequent deaths, long idle
  stretches, repetitive actions, rapid yaw flailing, position jumps and
  frequent dimension changes, but they never block acceptance and can miss
  subtle or slow bad play. Gameplay problems such as going AFK, flailing
  randomly, using macros, resetting over and over, farming deaths on purpose, or
  reusing takes must still be judged by a human reviewer.
  [`docs/REVIEWER.md`](docs/REVIEWER.md) explains exactly what is automated and
  what to look for.
- Everything is local unless you personally choose to share a bundle or model
  pack. The only network features are the optional Relay pieces: the server
  observer mod posts observations over HTTPS to the relay you configure, and
  the AI host's relay client polls it. Only observations travel - never player
  actions - and no gameplay data is uploaded anywhere else.

## Privacy, consent and your files

- **Recorder is local-only.** Version 0.1.0 has no account, telemetry or upload
  code. Raw takes are stored under
  `%LOCALAPPDATA%\Ferncove\Recorder\worlds\<world-id>\recordings\<player>\<take>\`
  and are not modified by Review.
- **Export is your choice.** The consent checkbox is unticked by default; no
  bundle is created until you agree. Exported gameplay data is offered under the
  Ferncove Data Grant (version 1.0, in
  [`apps/recorder/assets/DATA_GRANT.txt`](apps/recorder/assets/DATA_GRANT.txt)),
  which is separate from the MIT software license. You keep ownership; the
  project will not sell your data or publish your raw session bundle. To ask
  about deletion of an exported bundle, contact the project maintainer and quote
  its `bundle_id` from `manifest.json`. Models trained before a deletion cannot
  be un-trained. See also
  [`apps/recorder/assets/PRIVACY.txt`](apps/recorder/assets/PRIVACY.txt).
- **What a bundle contains.** A bundle is an allowlist-built ZIP containing
  sanitized gameplay rows (about 20 rows per second), a coarse 48×27 semantic
  block view and a 16×16×16 block sample (5 times per second), sanitized take
  metadata, validation summary, notices and a manifest of file hashes. The view
  is **not** a screenshot or video and contains no textures, but it does describe
  the layout around your character, including buildings.
- **What a bundle excludes.** Export removes chat, free-text notes, display
  name, player aliases, world save, logs, `session_id`/`world_id`, exact start
  and end times (coarsened to the hour), row fields such as `name`, `t`, `note`,
  `quality`, `task`, `goal_dir`, `goal_dist`, meta identity fields, entity
  `guid`s and `player:<name>` references. See [`docs/DATA.md`](docs/DATA.md)
  for the exact redaction list.
- **Review stays local.** Review has no network code, never uploads, and never
  edits the source bundle. Its ledger, notes, tags and optional accepted copies
  live under `%LOCALAPPDATA%\Ferncove\Review\`. Review findings describe leak
  categories without storing the raw secret text.
- **Other components.** Player is offline. Relay is the only outbound-network
  component: the server observer mod posts observations over HTTPS to the relay
  you configure and the AI host's relay client polls it. Observation bodies stay
  in memory only, TLS is required off loopback, and player actions never
  traverse it. Use a dedicated AI account and get consent from the server owner
  and players before observing anyone. See [`docs/REMOTE.md`](docs/REMOTE.md).
- **No hidden data collection.** This repository contains no gameplay datasets,
  raw takes, bundles, checkpoints, reference weights or release archives - only
  code, mods, docs and small synthetic test fixtures. Never commit or attach
  gameplay data to GitHub issues, pull requests or releases.

### Where files live

| What | Default location |
|---|---|
| Raw recordings (Recorder) | `%LOCALAPPDATA%\Ferncove\Recorder\worlds\<world-id>\recordings\<player>\<take>\` |
| Exported bundles | `Documents\Ferncove Contributions\` (one `.zip` + `.zip.sha256` per export) |
| Review ledger and state | `%LOCALAPPDATA%\Ferncove\Review\` (`review-state.json`, `decisions.jsonl`, `accepted\<bundle_id>\`, transient `cache\`) |
| Accepted takes / future datasets | Anywhere you choose (fresh folders; never inside the repository) |

## System requirements and status

- **Operating system:** Windows 10/11 x64. Portable ZIP packages; no installer;
  binaries are unsigned for now (SmartScreen may warn). No Linux or macOS
  packages.
- **Recorder, Review, Player, Relay:** no GPU, no ROCm and no account needed.
  Only Relay and the observer mod use the network.
- **Disk space:** long recordings grow quickly (about 2-3 GB for a 10-hour take,
  and Review shows a projected 10-hour size). Keep room for raw takes and
  accepted copies.
- **Validation status:** Recorder has not yet been validated with real external
  contributor sessions, and code signing is deferred. Relay loopback tests and a
  manual loopback slice pass, but the observer mod and public-CA TLS have not
  been run live against a real Luanti server yet. The Data Grant and Privacy
  notice are plain-language documents, not legal advice, and are meant to be
  reviewed by the project owner before public contributions.

## Troubleshooting for beginners

- **Windows warns when I start an `.exe`.** Builds are not code-signed yet.
  Download only from the official release page, check the file against
  `SHA256SUMS.txt`, and do not run copies from unknown sources.
- **The Accept button is greyed out in Review.** Read the blockers and the
  checklist in [`docs/REVIEWER.md`](docs/REVIEWER.md); you can still record
  Reject, Needs follow-up or Pending. If a bundle is blocked or damaged, do not
  edit it by hand - ask the contributor for a clean export.
- **Review says it cannot find a source or ledger path.** See the FAQ in
  [`docs/REVIEWER.md`](docs/REVIEWER.md). Use the same state folder for all
  reviews so duplicate checks remember earlier bundles.
- **Where is the gameplay dataset?** None is published in GitHub. High-quality
  datasets will be hosted externally (for example Google Drive) once the
  training software is public; only official links announced by the project
  should be used. See [`docs/DATASETS.md`](docs/DATASETS.md).
- **The Recorder did not create a ZIP bundle.** The consent box must be ticked
  before export, and the take must be stopped/finalized cleanly. Raw takes stay
  in the Recorder data folder.
- **How do I build or package from source?** See
  [`docs/BUILDING.md`](docs/BUILDING.md) and [`docs/RELEASING.md`](docs/RELEASING.md).

## Documentation

- [`docs/REVIEWER.md`](docs/REVIEWER.md) - plain-language guide to Ferncove
  Review, automated checks, advisory quality signals, manual red flags (AFK,
  intentional deaths, macros, reused takes and more), notes/tags and
  troubleshooting.
- [`docs/DATA.md`](docs/DATA.md) - raw takes vs bundles, privacy redactions,
  review flow and the hand-off to future training tools.
- [`docs/DATASETS.md`](docs/DATASETS.md) - dataset hosting policy (no datasets in
  GitHub; future external hosting), integrity, consent and how to prepare data.
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) - components, observation/action
  contract and the public/private scope.
- [`docs/REMOTE.md`](docs/REMOTE.md) - observation relay runbook and server pack.
- [`docs/BUILDING.md`](docs/BUILDING.md) - build, test and staging notes.
- [`docs/RELEASING.md`](docs/RELEASING.md) - local release packaging and checksums.
- [`LICENSE`](LICENSE) and [`THIRD-PARTY-NOTICES.md`](THIRD-PARTY-NOTICES.md) -
  software license (MIT) and third-party licenses (Luanti, Mineclonia and
  others).
- App guides: [`apps/recorder/README.md`](apps/recorder/README.md),
  [`apps/reviewer/README.md`](apps/reviewer/README.md),
  [`apps/player/README.md`](apps/player/README.md),
  [`apps/relay/README.md`](apps/relay/README.md).

## Developer and source-build notes

Ferncove is Rust (edition 2021) plus PowerShell build scripts and Luanti Lua
mods; there is no Node or Python build step. Prerequisites are Rust stable with
the MSVC toolchain and Visual Studio Build Tools (C++ linker/Windows SDK).
Recorder release staging additionally needs a Luanti 5.18.1 + Mineclonia
0.124.1 source tree passed with `-LuantiSource` or `FERNCOVE_LUANTI_SOURCE`,
and a dataset validator executable (`-ValidatorExe` or
`FERNCOVE_VALIDATOR_EXE`; bundled as `tools\ferncove.exe` in official Recorder
packages).

Each public app is its own Cargo package. From the repository root:

```powershell
Push-Location apps\recorder; cargo build --release; Pop-Location   # -> target\release\ferncove-recorder.exe
Push-Location apps\reviewer; cargo build --release; Pop-Location   # -> target\release\ferncove-review.exe
Push-Location apps\player;   cargo build --release; Pop-Location   # -> target\release\ferncove-player.exe
Push-Location apps\relay;    cargo build --release; Pop-Location   # -> target\release\ferncove-relay.exe
```

Environment variables prefer `FERNCOVE_*` and fall back to legacy `MINIAGI_*`
names where they existed. Internal mod IDs (`miniagi_agent`, `miniagi_bridge`,
`miniagi_recorder`, `miniagi_collector`), control directories, settings keys,
schema numbers and legacy bundle formats are kept unchanged for compatibility
with existing worlds and takes.

See [`docs/BUILDING.md`](docs/BUILDING.md) for build/test commands and
[`docs/RELEASING.md`](docs/RELEASING.md) for staging packages and checksums.
Source builds are packaged locally with `.\scripts\release.ps1`; nothing in the
scripts pushes to a remote or uploads data.
