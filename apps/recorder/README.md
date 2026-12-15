# Ferncove Recorder

A small, local-first recorder for **real human play** in Luanti with the
Mineclonia game. It is built for people outside the project: unzip one folder,
run one `.exe`, play however you want, stop, and optionally export a `.zip` that
you can send to the Ferncove project.

- No account, no sign-in, no telemetry, and no upload in this version.
- No tasks, goals, routes, timers, or required play style.
- Raw sessions stay on the contributor's PC until they choose to export.
- The recording uses the same observation/action contract as the Ferncove
  trainer, so it can be trained on without conversion.

Status: **0.1.0 release candidate**, Windows 10/11 x64, portable ZIP. The app and
the end-to-end path are tested; no real external contributor sessions exist yet.

## What a contributor does

1. Keep the whole extracted folder together. Do not move the `.exe` out of it.
2. Run `ferncove-recorder.exe`.
3. Read the one-page agreement, pick a display name, and click **Agree &
   continue**. The display name is local only and is never put in a bundle.
4. Click **Play a new world** (or **Continue playing**). A local game server and
   the normal Luanti client open in their own window. Recording starts
   automatically when the player joins.
5. Play normally, for as long as they like.
6. Stop with **Stop & Save** in the Recorder window, the **F8** global hotkey,
   or by closing the game window. Wait for the check to finish.
7. If the check passes, optionally click **Export a copy**, tick the Data Grant
   box, and create a `.zip`. The app never uploads it.

There is no minimum duration and no scoring. A 30-second session is a valid
test; longer sessions are more useful.

## What is recorded

At 20 Hz, for each gameplay tick:

- player position, velocity, look direction and control buttons;
- health, hunger, breath, experience, hotbar and full inventory, item wear;
- the current aim target and in-game time.

At 5 Hz:

- a **48x27 semantic depth view** (120x90 degree field of view, 64 blocks):
  block/entity categories and distances, not textures or colours;
- a **16x16x16 block sample** encoded as palette RLE.

These views are descriptions of nearby blocks and creatures. They are **not
screenshots, video, or audio**, and they do not contain the player's screen.

Session metadata contains duration, quality flag, row/frame counts, app/game/mod
versions, a random contributor ID, a random take ID, a coarsened date, and
checksums.

## What is not recorded

- The screen, desktop, microphone, webcam, or keyboard outside the game.
- Chat messages, the display name, player alias, real name, email, or account.
- Raw game/server logs, the world save, passwords, IP addresses, or the computer
  username.
- Other files or other games on the computer.

## Where things live

- Data root: `%LOCALAPPDATA%\Ferncove\Recorder`
  - `profile.json`, `config.json`
  - `worlds\<world-id>\` (world save and raw takes)
  - `sessions\` (one JSON record per session)
  - `logs\`
- Raw takes: `worlds\<world-id>\recordings\<player>\<take>\`
- Exported bundles: the folder chosen in the export screen; the default is
  `Documents\Ferncove Contributions`.

Deleting a session from the Library removes its local session record and take.
A bundle already exported elsewhere is not touched.

## Check results

The bundled validator is the Ferncove dataset validator (`dataset check`),
pinned into the release:

| Result in the app | Meaning |
|---|---|
| **Saved and ready to share** | validator passed, 0 errors, 0 warnings |
| **Saved, with a note** | validator passed, warnings > 0 (for example a few skipped view frames) |
| **Couldn't use this session** | validator did not pass |

Only a passed session offers **Export a copy**. Warnings are shown in plain
language and do not hide the raw file.

## Export bundle

An export is an allowlist-built ZIP:

```text
manifest.json          first entry; hashes every payload file
LICENSE.txt            Ferncove Data Grant for this data
PRIVACY.txt
README.txt
THIRD-PARTY.txt
take/meta.json         sanitized metadata
take/000001.jsonl ...  sanitized gameplay shards
validation/report.json validator summary
```

Sanitization removes the display name, player alias, notes, quality hints,
authored-task fields, absolute paths, world/session IDs, entity GUIDs, and
`player:` entity names. The take gets a random `take_uid`; the contributor gets a
random `contributor_id`. Dates are coarsened. A `.sha256` file is written next to
the ZIP.

The Data Grant is explicit and unticked by default. No bundle is created until
the contributor ticks it.

## Build and release

```powershell
cd apps\recorder
cargo test --release --lib -- --test-threads=1
cargo build --release
powershell -ExecutionPolicy Bypass -File .\scripts\stage.ps1 -Zip `
  -LuantiSource C:\path\to\luanti -ValidatorExe C:\path\to\validator.exe
```

Outputs:

- `dist\Ferncove-Recorder-0.1.0\` - the portable bundle directory
- `dist\Ferncove-Recorder-0.1.0.zip` - the shareable ZIP
- `dist\Ferncove-Recorder-0.1.0.zip.sha256`

`-LuantiSource` (or the `FERNCOVE_LUANTI_SOURCE` environment variable; the
legacy `MINIAGI_LUANTI_SOURCE` is also accepted when the new name is unset)
must point at a Luanti 5.18.1 tree with Mineclonia 0.124.1 installed.
`-ValidatorExe` (or `FERNCOVE_VALIDATOR_EXE`) supplies the dataset validator
copied into `tools\ferncove.exe`. The public repository does not contain
Trainer, so pass the validator explicitly (the official Recorder release
bundles it as `tools\ferncove.exe`). The script copies only the needed
Luanti subset, never copies the source tree's `mods` folder wholesale, and
stages exactly the four legacy-ID Ferncove mods (`miniagi_agent`,
`miniagi_bridge`, `miniagi_recorder`, `miniagi_collector`), notices and
licenses, then writes `VERSION.json` with hashes. `verify` and staging both
reject unexpected mods, including any observer mod, so the relay observer is
never included in the Recorder package.

The staged bundle is verified on every start:

```powershell
.\ferncove-recorder.exe verify
```

This re-hashes `ferncove-recorder.exe`, `luanti\bin\luanti.exe`,
`tools\ferncove.exe`, and each mod tree. It is a consistency check for a complete,
unmodified bundle, not a cryptographic signature: a bundle whose files and
`VERSION.json` were both rewritten would still pass. Code signing is deferred.

## Command line

```text
ferncove-recorder.exe                     open the desktop app
ferncove-recorder.exe verify              verify bundle hashes
ferncove-recorder.exe smoke --data-dir <fresh-folder> --seconds 6
ferncove-recorder.exe --bundle <dir> --data-dir <dir>   open with overrides
ferncove-recorder.exe --help
```

`smoke` runs the whole record -> repair -> validate -> export path with no
window. Use a fresh data folder. It is a developer check, not a contributor
feature.

## Design decisions

- **Local-only MVP.** No upload endpoint, accounts, telemetry, or public
  hosting. Sharing is a ZIP the contributor sends however they choose.
- **File control channel.** The hidden server and the Recorder talk through
  `miniagi_collector\session.json`, `command.json`, `response.json` and
  `status.json` under the world. There is no localhost HTTP API. The legacy
  directory and mod IDs are kept for compatibility with existing worlds.
- **Pinned game and mods.** The bundle ships Luanti 5.18.1 and Mineclonia
  0.124.1 with the `miniagi_agent`, `miniagi_bridge`, `miniagi_recorder`, and
  `miniagi_collector` mods (legacy IDs; part of Ferncove).
- **One screen, few choices.** The app is deliberately plain: Home, Sessions,
  Settings. Long legal text is in scrollable dialogs, not a wall of checkboxes.
- **No model or GPU work.** The Recorder records; it does not train or run the
  model.

## Known limitations (0.1.0)

- Windows x64 only. No installer, no code signing; SmartScreen may warn on first
  run. The ZIP is the distribution format.
- No upload, hosting, accounts, or public sharing. Bundles are sent manually.
- Ferncove code, mods and assets are MIT-licensed (see the repository root
  `LICENSE` and the package `LICENSE.txt`); bundled Luanti and Mineclonia keep
  their upstream licenses (`THIRD-PARTY.txt` and `licenses\`). Exported gameplay
  data is offered separately under the Ferncove Data Grant.
- No formal legal/privacy review yet.
- No real external contributor sessions have been validated with this app yet.
- The 48x27 views are semantic depth/category maps, not rendered screenshots.
  They are enough for the contract but not for pixel-based video models.
- F8 is a global hotkey and can conflict with another app; Stop & Save and
  closing the game window are the fallbacks.
- The app has unit tests for path/sanitization/formatting helpers, atomic
  writes and ID validation, session repair/recovery, incremental log matching,
  bundle verification, and validator report summaries. Run them with
  `cargo test --release --lib -- --test-threads=1`. The main confidence comes
  from the headless smoke path (record -> validate -> export) and Ferncove
  Review's independent scan of the exported bundle. The GUI click-through has
  not been completed on a contributor machine in this release environment.

## Evidence

- Headless smoke (`ferncove-recorder.exe smoke --data-dir <fresh> --seconds 6`)
  records a short take, runs repair/validation and exports a sanitized bundle.
  The bundle was accepted by Ferncove Review (format/license/hash/leak/dedup and
  independent validation all passed, zero disagreements).
- Release ZIPs are produced by `scripts\release.ps1` (which calls
  `apps\recorder\scripts\stage.ps1 -Zip`) and listed in `release\SHA256SUMS.txt`
  with a sibling `.zip.sha256`; hashes are not duplicated here because they
  change whenever the package is rebuilt.

## Related documents

- `design/README.md` and `design/mockup.html` - visual/copy spec.
- `assets/DATA_GRANT.txt` - data terms for exported gameplay.
- `assets/PRIVACY.txt` - what is and is not recorded.
- `licenses/THIRD-PARTY.txt` - bundled software notices.
- `docs/ARCHITECTURE.md` - observation/action contract and system overview.
- `docs/REVIEWER.md` - bundle review checks and validator contract details.
