# Ferncove Review — reviewer guide

Ferncove Review is a local Windows app and command-line tool for checking
contributor bundles before they go into a training dataset. It verifies files
and hashes, validates gameplay rows, scans for privacy leaks and exact
duplicates, shows a small semantic preview and action statistics, and records
your decision in a local ledger.

**Ferncove Review is local-only and never uploads anything.** It has no network
code, no accounts and no telemetry. It opens bundles read-only, never edits or
deletes the original bundle, and stores your decisions, notes, tags and optional
accepted copies only in a local state folder on your PC.

Review is a **decision aid, not a legal certification and not an automatic
quality judge**. Its automated checks catch damaged, inconsistent, leaky or
exactly duplicated bundles. It also computes **advisory gameplay-quality
signals** (frequent deaths, long idle stretches, repetitive actions, rapid yaw
flailing, large position jumps and frequent dimension changes) shown as a
`data_quality` WARN; these are heuristics only and **never block Accept or prove
quality**. They cannot reliably detect intent or subtle bad play such as going
AFK briefly, dying on purpose slowly, flailing in short bursts, macro spam, fast
resets or roughly copied/reused takes. Those remain manual-review checks
described in [Advisory quality signals and manual red flags](#8-advisory-quality-signals-and-manual-red-flags).
If in doubt, **reject or ask for follow-up** - do not accept.

## Contents

1. [Words you need](#1-words-you-need)
2. [Install and launch](#2-install-and-launch)
3. [GUI walkthrough](#3-gui-walkthrough)
4. [CLI reference and examples](#4-cli-reference-and-examples)
5. [What Review checks automatically](#5-what-review-checks-automatically)
6. [Privacy, leak and duplicate checks in detail](#6-privacy-leak-and-duplicate-checks-in-detail)
7. [Good vs bad or polluted data](#7-what-makes-a-good-recording-vs-bad-or-polluted-data)
8. [Advisory quality signals and manual red flags](#8-advisory-quality-signals-and-manual-red-flags)
9. [From Review to training](#9-from-review-to-training)
10. [Notes and tag conventions](#10-notes-and-tag-conventions)
11. [FAQ and troubleshooting](#11-faq-and-troubleshooting)

## 1. Words you need

- **Take:** one continuous recording session. A take folder contains
  `meta.json` and numbered row files such as `000001.jsonl`, `000002.jsonl`.
- **Bundle:** a sanitized `.zip` exported by Ferncove Recorder (or an extracted
  copy of that ZIP). It contains `manifest.json`, `take/meta.json`, the
  `take/*.jsonl` shards, `validation/report.json`, `README.txt`, `LICENSE.txt`,
  `PRIVACY.txt` and `THIRD-PARTY.txt`. A `.zip.sha256` file is normally written
  next to the ZIP at export time. Legacy `miniagi-collector-bundle` v1 ZIPs are
  also accepted. See [`DATA.md`](DATA.md) for the exact layout.
- **Raw take vs bundle:** the raw take is the contributor's local recording.
  The bundle is the sanitized copy they choose to export; Review never modifies
  the raw take or the source bundle.
- **Manifest:** `manifest.json` lists each bundle file with its byte size and
  SHA-256 hash, the bundle/take/contributor IDs, and declarations about consent,
  the data grant and privacy redactions.
- **Ledger:** Review's local memory of every bundle it has scanned. It is stored
  in `review-state.json` and an append-only `decisions.jsonl` inside the state
  folder. It is what makes duplicate and train/eval group-conflict checks work
  across bundles.
- **Candidate group (`train` or `eval`):** a local label saying which side of a
  dataset split a bundle should go to. All takes from one contributor must stay
  in the same group; Review blocks accepting the same contributor into two
  different groups.
- **Accepted copy:** an optional, single-use copy of an accepted original bundle
  under the state folder's `accepted\<bundle_id>\` directory. It never overwrites
  an earlier copy.
- **Preview:** a 48×27 coarse semantic block view, **not** a screenshot or
  video. It shows block/entity categories and distances for the first up to
  8 eye frames in the take.
- **Blocker / eligibility:** an automated reason that prevents Accept. A bundle
  with no blockers is shown as `READY TO ACCEPT`; otherwise it is `BLOCKED`.

## 2. Install and launch

Release builds are portable ZIPs (no installer). Extract
`Ferncove-Review-0.1.0-windows-x64.zip` into its own folder. You need Windows
10/11 x64; no GPU, ROCm or network connection is required. Binaries are not
code-signed yet, so Windows SmartScreen may warn — check the released
`SHA256SUMS.txt` before running, and only use copies from the official release.

Open the **GUI** by double-clicking `ferncove-review.exe` or running:

```powershell
.\ferncove-review.exe
.\ferncove-review.exe gui --state-dir D:\review-state
```

The **CLI** is the same executable. In PowerShell:

```powershell
.\ferncove-review.exe --help
.\ferncove-review.exe scan .\my-bundle.zip
.\ferncove-review.exe list
```

The default state folder is `%LOCALAPPDATA%\Ferncove\Review\`:

```text
review-state.json              atomic ledger of entries
decisions.jsonl                append-only decision history
accepted\<bundle_id>\bundle\   accepted copies (only when requested)
accepted\<bundle_id>\decision.json
cache\                         transient scan extraction folder (cleaned up)
```

Use `--state-dir DIR` (or the GUI's state folder override) if you need a
different location. Use the **same** state folder consistently so duplicate and
group-conflict checks can see earlier bundles. Review is single-user local
software: do not run the GUI and CLI writers against the same state folder at
the same time, and do not treat it as multi-user synced software.

If building from source instead: `cargo build --release` (or
`cargo test --release` for tests) inside `apps\reviewer` produces
`apps\reviewer\target\release\ferncove-review.exe`. See [`BUILDING.md`](BUILDING.md).

## 3. GUI walkthrough

The window opens at 900×600 and is mouse-driven (there are no keyboard
shortcuts). The top bar shows the state folder and the reminder:
*local only, never uploads, read-only on raw bundles*.

### Step 1 — Open a bundle

1. Click **Open bundle ZIP...** and choose a `.zip`, or click
   **Open extracted folder...** to review a folder containing an extracted
   bundle.
2. Wait while the spinner says *Scanning bundle: safe extraction, hash
   verification, independent validation, leak scan...*. Scanning runs in the
   background, has no cancel button, and extracts ZIPs only to a transient
   cache. Safety caps apply: at most 2000 entries, 16 GiB total uncompressed and
   4 GiB per file (JSONL lines are capped at 1 MiB; manifest 16 MiB, meta
   4 MiB, validation report 16 MiB).
3. When it finishes, the status reads **Scan complete: ready to accept.** or
   **Scan complete: blocked (N reason(s)).** A scan error appears as
   `Scan failed: ...` (see [FAQ](#11-faq-and-troubleshooting)).

The **Recent bundles** panel on the left lists previously scanned entries
(newest first), with a decision status dot and a summary such as
`rows · eligible/blocked`. Selecting an old entry shows its stored ledger
record only; click **Re-scan selected source** to load the full checklist,
preview and action bars and enable decisions. If the source has moved, Review
says *Source path is not available* — re-open the bundle from its new location.

### Step 2 — Read the checklist and blockers

The centre panel starts with `READY TO ACCEPT` or `BLOCKED`, followed by the
blocker list (if any). Below are the identity grid and the checklist:

- **Identity grid:** Bundle ID, Take UID, Contributor, ZIP SHA-256, sibling
  `.sha256` status, manifest files listed/present/verified, and validation
  stats.
- **Checklist rows:** each check has a coloured status:
  - **PASS** — the check passed.
  - **FAIL** — an automated failure; it blocks Accept.
  - **WARN** — something worth inspecting, but not by itself an Accept blocker
    (for example `manifest.json` not being the first ZIP entry, or a missing
    privacy redaction declaration).
  - **INFO** — informational only (for example no sibling `.sha256` for a ZIP,
    or sibling checks not applicable to a folder).
- **Expandable details:** *Verification errors*, *Independent validation
  errors*, *Summary disagreements*, and *Validation warnings* list specifics.
- **Leak findings:** either `No leak patterns found in bundle files.` or the
  findings (with descriptions, never raw secret values). All bundled files are
  scanned: manifest, take metadata, notices, validation report and shards.
  Critical findings block Accept; warnings do not but should be reviewed.
- **Gameplay quality signals (advisory):** the `data_quality` checklist row is
  PASS when no heuristic fires and WARN when one or more alerts fire. The panel
  also shows the underlying counters (dead rows/death transitions, idle rows and
  longest idle run, action changes/longest same-action run, yaw reversals,
  position jumps, dimension changes). WARN never blocks Accept.
- **Dedup findings:** duplicate/leakage findings and contributor groups already
  in use.

### Step 3 — Inspect the preview and statistics

- **Semantic preview:** labelled *Coarse semantic block view (not a
  screenshot)*. Use **< Prev** and **Next >** to step through the first up to
  8 decoded eye frames (not the whole take). The frame line shows
  `Frame i/n · tick ... · view_tick ...`. The grid is 48×27 cells; hover a cell
  to see `miss`, `block palette N at D blocks`, or `entity NAME at D blocks`.
  Cell `(23,13)` is the crosshair; the legend explains miss/entity/block
  colours. No preview frames produces a warning.
- **Action distribution (all valid-action rows):** horizontal bars for:
  - Movement: stop, forward, back, left, right
  - Yaw step: −4 through +4
  - Pitch step: −2 through +2
  - Buttons: jump, sneak, sprint, dig, place
  - Hotbar slot: keep, slot 1 through 9

  The panel also shows the number of rows with valid actions and distinct
  action codes. These bars are **clues for manual review, not quality gates** —
  for example, almost all movement `stop` could suggest an idle/AFK take, while
  heavily concentrated jump/dig/place could suggest spam, but neither proves
  anything by itself.
- **Basic stats:** rows, ticks, duration, shards, eye frames, cube frames, full
  state on eye frames, dropped/state errors, write errors, tick gaps, moving and
  looking rows, jump/dig/place rows, shard bytes, projected 10-hour GB,
  inventory stacks, item types, entity types and palette IDs seen. Review also
  shows the validator scope note: its validation is an independent
  re-implementation of schema-2 row and view rules, not the Recorder's validator
  binary.

### Step 4 — Review manually, add notes/tags/group

Before deciding, read the advisory quality alerts if present and apply the human checks in [Advisory quality signals and manual red flags](#8-advisory-quality-signals-and-manual-red-flags).
Then in the bottom decision panel:

- **Note:** a local free-text note (up to 4000 characters) kept in the ledger,
  never uploaded. The hint says *local note (never uploaded)*.
- **Tags:** comma-separated local tags (up to 32 tags, each up to 64
  characters, trimmed and deduplicated). They never change automated checks.
- **Group:** choose `none`, `train`, or `eval`. Review warns/blocks on
  contributor train/eval group conflicts against the ledger. Pick one group per
  contributor and stay consistent.
- **Copy original to accepted/:** tick this if you are accepting and want a
  protected copy under `accepted\<bundle_id>\`. It never overwrites; ticking is
  optional.

### Step 5 — Choose a decision

All decision buttons require a fresh scan of the selected bundle. The buttons
are:

- **Accept** — enabled only when the fresh scan is `READY TO ACCEPT` and no
  duplicate/leakage conflict exists for the chosen group. If disabled, the
  panel explains the blockers. Accept records the decision and, if ticked,
  copies the original into `accepted\<bundle_id>\`.
- **Reject** — records `rejected` for a bad, polluted, damaged or unwanted
  bundle; allowed even when the scan is blocked.
- **Needs follow-up** — records `needs_followup` when something needs a
  contributor answer, evidence, re-export or a second human opinion.
- **Pending** — records `pending` (the default state) for “not finished yet”.

The result message confirms the decision and, if copied, the accepted-copy
path. When you accept a bundle whose ZIP you opened, the accepted copy keeps
the original ZIP filename under `accepted\<bundle_id>\bundle\`. When you opened
an extracted folder, Review copies the allowlisted bundle files (including
`take\`) into `accepted\<bundle_id>\bundle\`. Review re-hashes files while
copying and refuses to overwrite an existing accepted copy.

The **Trainer (not part of this public repository yet) does not read `.zip`
bundles.** When training tools are available, extract an accepted ZIP into a
folder and point the trainer at the folder that directly contains `meta.json`
and the numbered `.jsonl` shards (for a folder input that is
`accepted\<bundle_id>\bundle\take`). See [From Review to training](#9-from-review-to-training).

## 4. CLI reference and examples

Run from the folder containing `ferncove-review.exe`:

```text
ferncove-review.exe [gui] [--state-dir DIR]
ferncove-review.exe scan <bundle.zip|dir> [--state-dir DIR] [--json]
ferncove-review.exe decision <bundle.zip|dir> <decision> [options]
ferncove-review.exe list [--state-dir DIR] [--json]
ferncove-review.exe --help
```

Decisions accept `accept` (or `accepted`), `reject` (or `rejected`),
`followup` (or `needs_followup` / `needs-followup`) and `pending`. Options for
`decision`:

```text
--note TEXT                       local note (never uploaded)
--tag TAG                         local tag; repeat the flag to add more
--group train|eval|none           candidate group (none clears it)
--accept-copy                     only with `accept`; copy original, never overwrite
--state-dir DIR                   override state folder
--json                            print the recorded event as JSON
```

Absent `--note`, `--tag` or `--group` options keep the existing ledger values
for that bundle; the GUI sends the current field contents, so clearing a field
in the GUI clears it. `decision` re-scans the bundle before recording anything.

### Scan

```powershell
# Human-readable checklist
.\ferncove-review.exe scan .\alice-take-01.zip

# Machine-readable report (checks, verification, validation, leaks, dedup,
# eligibility, preview frames, ledger info)
.\ferncove-review.exe scan .\alice-take-01.zip --json
```

`scan` records or updates the bundle in the ledger. Exit code `0` means the
scan completed even if the bundle is blocked; `1` is an I/O, archive or ledger
error; `2` is a usage error.

### Record a decision

```powershell
# Accept a clean, manually reviewed take and make the accepted copy
.\ferncove-review.exe decision .\alice-take-01.zip accept `
  --note "Clean 42-minute survival take; reviewed preview/actions." `
  --tag "clean" --tag "survival" --group train --accept-copy

# Reject a bundle with a manual-review problem
.\ferncove-review.exe decision .\bob-take-03.zip reject `
  --note "Contributor confirmed repeated intentional deaths to farm spawn." `
  --tag "suicide-farming" --tag "intentional-death"

# Ask for follow-up or leave it pending
.\ferncove-review.exe decision .\carol-take-02.zip followup `
  --note "Ask contributor to re-export; original ZIP is truncated." `
  --tag "truncated"
.\ferncove-review.exe decision .\dave-take-01.zip pending `
  --note "Waiting for second reviewer."
```

`decision` exits `0` on success, `1` if the decision is refused/blocked (for
example accepting an ineligible bundle or a duplicate/group conflict), and `2`
for usage errors. `--accept-copy` with anything other than `accept` is a usage
error. `decision --json` prints the state file, decisions file, accepted-copy
path (if any) and the recorded event.

### List the ledger

```powershell
.\ferncove-review.exe list
.\ferncove-review.exe list --json
```

`list` prints the ledger entries and decisions. A missing state folder is
treated as an empty ledger (exit `0`); a corrupt ledger is an error (exit `1`).

## 5. What Review checks automatically

Acceptance is fail-closed: **Accept is allowed only when bundle verification
has zero errors, independent validation passes with zero errors and zero
summary disagreements, there are zero critical leak findings, and there is no
duplicate/leakage conflict in the local ledger.** The GUI additionally requires
a fresh scan in the current session.

### Checklist categories

| Check ID | Plain meaning | Normally blocks Accept? |
|---|---|---|
| `entry_safety` | Safe paths and archive/folder limits: no absolute/drive paths, `..`, backslashes, control characters, encrypted entries, symlinks or reparse points, duplicate names, unexpected entries, or size/entry caps; only allowlisted payload names. | Yes (FAIL) |
| `manifest_present` | `manifest.json` exists and is readable. | Yes |
| `manifest_format` | Manifest format is `ferncove-bundle` (or legacy `miniagi-collector-bundle`) and version is 1. | Yes |
| `manifest_first` | `manifest.json` is the first ZIP entry. Exporter writes it first; a non-first manifest is a warning for compatibility, and folder input is not applicable. | No (WARN/INFO) |
| `manifest_identity` | Non-empty `bundle_id`, `take.take_uid`, `contributor.id`; manifest `take_uid` agrees with `take/meta.json`. | Yes |
| `files_listed` | `files[]` entries are well formed (allowlisted path, byte count, 64-hex SHA-256, no duplicates, required docs, metadata, report and at least one shard listed). | Yes |
| `required_documents` | Required payload files are listed: `README.txt`, `LICENSE.txt`, `PRIVACY.txt`, `THIRD-PARTY.txt`, `take/meta.json`, `validation/report.json` and shards. | Yes |
| `payload_hashes` | Every listed file is present and its bytes and SHA-256 match the manifest. | Yes |
| `no_missing_files` | No listed file is missing from the ZIP/folder. | Yes |
| `no_extra_files` | No unlisted/extra file is inside the bundle. | Yes |
| `consent_license` | Consent block is present (version, text SHA-256, accepted time, scope includes `training`); license ID is `Ferncove-Data-Grant-1` or legacy `MiniAGI-Data-Grant-1`; consent hash matches the license text hash; `LICENSE.txt` matches that hash. | Yes |
| `privacy_flags` | Privacy declarations confirm no display name, notes, chat, logs or world are included, and `world_id_included` is false; a missing declaration block or false `player_entities_removed` is a warning. | Yes for errors; inspect warnings |
| `sibling_sha256` | For ZIP input, the optional sibling `.zip.sha256` matches the ZIP hash. Absent is informational; mismatch, malformed or unreadable is a failure; folder input is not applicable. | Yes on mismatch/malformed |
| `independent_validation` | Independent schema-2 row and view validation (see below). | Yes |
| `report_consistency` | Recomputed stats agree with `validation/report.json`, `manifest.validation` and `manifest.take`; any disagreement fails. | Yes |
| `leak_scan` | Leak-pattern scan of manifest, take metadata, notices, validation report and shards (see below). | Yes for critical findings |
| `data_quality` | Advisory gameplay-quality signals: PASS when no heuristic alert fires, WARN when one or more alerts fire (see section 8). | **No** (WARN only, never blocks) |
| `dedup` | Local ledger duplicate and train/eval contributor-group checks against non-rejected ledger entries (see below). | Yes for duplicate/leakage findings |

### Independent validation (what the rows must satisfy)

Review re-implements the schema-2 checks rather than running the Recorder's
validator binary. It checks, among other rules:

- `take/meta.json` is schema 2, has a non-empty `take_uid` and quality, is
  finalized (`finalized: false` fails), and has sensible numeric fields.
- Shards are numbered contiguously (`000001.jsonl`, `000002.jsonl`, ...); rows
  parse as JSON objects with `v == 2`, integer ticks that increase without
  duplicates or backward steps, finite position (`pos.x/y/z`) and health (`hp`),
  finite `dyaw`/`dpitch`, and no authored hint fields `task`, `goal_dir` or
  `goal_dist`.
- `action` has integer fields in range: `mv` 0..4, `yaw` 0..8, `pitch` 0..4,
  `buttons` 0..31, `hotbar` 0..9, and must agree with the row's controls/look
  deltas (`aux1` and `sprint` are equivalent for the sprint bit); hotbar slot
  alignment is checked across rows.
- `inventory_v2`, `view` (`rle2_v1`, 48×27, 1296 cells, valid runs and entity
  codes) and `vox16` (cube dimension 1..64, valid RLE run pairs, sum equals
  `dim^3`) are checked when present, including tick agreement.
- Tick gaps are compared with `meta.dropped`/`write_errors`; unexplained gaps
  fail. Final warnings cover missing view/cube frames, missing bridge
  `server_time`/`xp`, and counts of dropped/state/write errors.

It does **not** check every optional field in the schema (for example some
velocity, look, breath, hunger, bridge and held-item fields). The separate
`validation.quality_signals` block adds advisory gameplay heuristics (section
8) that never change `passed`; it is still not a gameplay-quality validator.
The report records the structural validator's scope in `validator_scope`.

### Eligibility blocker messages

When a scan is not accept-eligible, the blockers use these forms:

- `bundle verification failed (N error(s))`
- `independent validation failed (N error(s), M summary disagreement(s))`
- `N critical leak finding(s)`
- `duplicate/leakage: <kind> (<detail>)`

The `dedup` kinds are `duplicate_bundle_sha256`, `duplicate_bundle_id`,
`duplicate_take_uid`, `overlapping_shards` and `contributor_group_conflict`.

## 6. Privacy, leak and duplicate checks in detail

### Leak scan (all bundle files)

Review scans `manifest.json`, `take/meta.json`, the `take/*.jsonl` shards, the
four notices (`README.txt`, `LICENSE.txt`, `PRIVACY.txt`, `THIRD-PARTY.txt`)
and `validation/report.json`. Notices and the report are scanned for text
patterns only; JSON key heuristics are not applied to report fields such as
`quality`. Findings store descriptions, not raw matched secrets.

**Critical findings (block Accept):**

- Text patterns in any scanned file: Windows drive-letter absolute paths,
  `Users\` / `Users/`, `AppData` (as a path segment, so `%LOCALAPPDATA%` in a
  notice is not flagged), and `player:` entity references.
- Forbidden row keys: top-level `name`; nested `name` keys (except allowed
  `wielded.name`, `br_target.name`, `view.entities[<digits>].name`);
  `note`/`notes`; `task`; `goal_dir`; `goal_dist`; `t`; `quality`; and `guid`
  (except allowed `br_target.guid` and `view.entities[<digits>].guid`). Unparsable
  row lines get a raw key-pattern fallback for `name`, `note`, `notes`, `task`,
  `goal_dir`, `goal_dist`, `t`, `quality` and `guid`.
- Metadata forbidden keys: identity keys (`name`, `display_name`, `player`,
  `player_name`, `alias`, `author`, `email`); `note`/`notes`; wall-clock keys
  (`started`, `ended`, `t`, `timestamp`, `created_at`, `wall_clock`);
  `session_id`/`world_id`; `task`/`goal_dir`/`goal_dist`; display-name-looking
  values or unexpected free text; `pilot-` alias-like strings; non-opaque take
  IDs or free-text quality/convention fields; and raw fallbacks in unparsable
  metadata for all of those forbidden keys.
- Manifest forbidden keys `name`, `note`, `notes`, `player`, `task`,
  `goal_dir`, `goal_dist`, `t` outside `included`, `redactions` and `files`
  (and a raw fallback in unparsable manifests for the same keys).

**Warnings (inspect, do not block by themselves):** non-UTF-8 row lines,
unexpected metadata fields/type changes, and known-field oddities. Leak
heuristics can miss novel encodings and can false-positive on name-like opaque
strings — if a finding looks like a real privacy leak, reject or ask for
follow-up and do not distribute the bundle. Separate from the leak scan,
`privacy_flags` verification fails if the manifest declares that display
names, notes, chat, logs or the world save are included, or that `world_id` is
included.

### Dedup and contributor group checks

Review compares each scanned bundle against every *other* non-rejected entry
in the same local ledger. Rejected entries are kept in the history but ignored
for duplicate and contributor-group checks, so a corrected re-export can be
accepted after the bad original was rejected. All findings block Accept:

- `duplicate_bundle_sha256` — same non-empty ZIP SHA-256.
- `duplicate_bundle_id` — same non-empty `bundle_id`.
- `duplicate_take_uid` — same non-empty take ID.
- `overlapping_shards` — any shard SHA-256 already used by another entry.
- `contributor_group_conflict` — the same `contributor_id` already has the
  other group (`train` vs `eval`) when you propose/record a group here.

Re-scanning the same entry is not a duplicate of itself. Dedup is **exact-hash
and ID matching only, against this local ledger only**: it does not detect
near-duplicates, edited copies, row-level overlap, takes re-exported with new
IDs, or data reviewed in a different state folder or on another machine. A
clean dedup result therefore does not prove a take is original (see manual
checks).

## 7. What makes a GOOD recording vs BAD or polluted data

A **good recording** is all of these:

- **Automatically clean:** every verification and validation check passes with
  no blockers, no critical leaks, no dedup/group conflict, and (for ZIPs) the
  sibling `.sha256` matches if supplied. Advisory quality alerts are absent or
  understood and accepted after manual inspection (they never block Accept).
- **Complete and continuous:** finalized take, contiguous schema-2 shards,
  monotonic ticks with no unexplained gaps, healthy share of valid view and cube
  frames, no significant dropped/state/write errors, and no validation-summary
  disagreements.
- **Appropriately scoped:** long and varied enough to be useful, with a
  meaningful mix of movement, looking and interactions (jump/dig/place), not
  just standing still or spinning in place.
- **Human-reviewed:** passes the manual checks below — genuinely human,
  purposeful, original play from a contributor whose group (`train`/`eval`) is
  consistent with their other takes.
- **Properly recorded in the ledger:** a clear note, useful tags, the right
  candidate group, and an accepted copy if the dataset workflow uses one.

**Bad or polluted data** must not enter training. That includes:

- Any bundle with an Accept blocker: failed manifest/hash verification,
  missing/extra files, unsafe archive entries, truncated/finalized-false
  metadata, row/action/view/vox16 errors, summary disagreements, critical
  privacy leaks, or exact duplicates/group conflicts.
- Damaged or truncated exports (bad ZIP, missing shards, failed JSON, size/entry
  caps hit, sibling `.sha256` mismatch). Review cannot repair a bundle; ask the
  contributor to re-export cleanly.
- Gameplay pollution: going AFK/idle, dying on purpose to farm deaths,
  random flailing, macro/automated spam, fast repeated resets, copied/reused
  takes, or other low-effort manipulation. **These are manual-review checks.**
- Anything suspicious you cannot resolve: leave it out (reject or follow-up).
  A larger dataset is never worth accepting data you do not trust.

## 8. Advisory quality signals and manual red flags

Review shows **advisory gameplay-quality signals** that can catch some obvious
bad-play patterns, but they are heuristics only: they never block Accept, never
change `passed`, and can miss subtle or slow bad play or flag unusual legitimate
play. A bundle can show no alerts and still be polluted. Use contributor
context, the bundle/recording notes, comparison with other takes, or inspect
the raw `take/*.jsonl` rows when you need more evidence. The GUI has no full
playback and no timeline view.

### What the advisory quality signals report

The signals are computed from existing row fields during validation, shown in
the GUI as **Gameplay quality signals (advisory only)**, serialized as
`validation.quality_signals` in `scan --json`, summarized by the `data_quality`
checklist row (PASS or WARN), and stored as an advisory alert count in the local
ledger. The underlying counters are:

- `dead_rows` / `death_events`: rows with `br_flags.dead == true` or `hp <= 0`;
  death transitions from an alive previous row (a dead first row counts).
- `idle_rows` / `longest_idle_run`: rows with no movement/look controls, no
  look delta, and hotbar keep/0; longest consecutive run.
- `action_change_rows` / `longest_same_action_run`: changes and longest
  identical run in the five-field action tuple `(mv, yaw, pitch, buttons,
  hotbar)` across valid-action rows.
- `yaw_reversals`: direction changes of non-zero yaw steps.
- `position_jumps`: consecutive rows whose 3-D displacement exceeds 64 blocks.
- `dimension_changes`: changes of `br_dimension` between consecutive rows.

Deterministic WARN alerts:

| Alert code | Fires when |
|---|---|
| `frequent_deaths` | `death_events >= 3`, or at least 100 rows and `dead_rows >= 5%` of rows. |
| `long_idle_stretch` | `longest_idle_run >= 200` rows (about 10 seconds at 20 Hz), or at least 200 rows and `idle_rows >= 25%` of rows. |
| `repetitive_action` | At least 200 valid-action rows and `longest_same_action_run >= 90%` (or at most 1 distinct action code). |
| `rapid_yaw_flailing` | At least 200 rows and `yaw_reversals >= 50%` of rows. |
| `position_jumps` | `position_jumps >= 3`. |
| `frequent_dimension_changes` | `dimension_changes >= 10`. |

An alert is a prompt to look closer, not proof of bad play and not an automatic
rejection. No alert does not prove good play. The thresholds can miss short or
low-rate bad behaviour.

### Dying on purpose / suicide farming / repeated intentional deaths

**Advisory signal only; intent is not automatically detected.** The
`frequent_deaths` alert and `dead_rows`/`death_events` counters can reveal
repeated deaths, but they cannot tell an accidental death from deliberate
suicide farming, and a low-rate or deliberate pattern under the threshold will
not alert. Review validates that `hp` is finite and counts dead rows; it does
not detect respawns or judge intent.

Signals to look for:

- A `frequent_deaths` WARN alert, or high `dead_rows`/`death_events` in the
  quality panel or `quality_signals`.
- Contributor notes, chat context, recording description or multiple takes that
  mention farming/resetting/fast deaths, or a suspiciously high death rate.
- Inspecting raw rows (`take\*.jsonl`) for repeated patterns of health (`hp`)
  dropping to 0 and then the player appearing back at a spawn/starting
  position (position jumping back, inventory resetting, or a new cycle
  beginning). There is no built-in report for this, so spot-check rows when you
  have reason to suspect it.
- Gameplay that deliberately walks into hazards, void, lava, mobs or falls
  over and over, or makes no attempt to survive; repeated short loops to the
  same death spot with little other activity.
- Takes that look fine in file checks but have implausible repetition of
  death/respawn cycles or a contributor whose other takes show the same
  pattern.

What to do: **reject** a confirmed suicide-farming / intentional-death take and
tag it (for example `suicide-farming`, `intentional-death`,
`repeated-deaths`); if it is only suspicious, choose **needs follow-up** to get
context or a second opinion, and never accept until resolved.

### AFK / idle / low-effort standing around

**Advisory signal only; long or partial idling can be missed.** Long duration
does not mean useful play. The `long_idle_stretch` alert fires on a long idle
run or a large idle share, but brief AFK, low-effort movement, or idling in the
middle of otherwise busy rows may not alert.

Signals: a `long_idle_stretch` WARN alert; very low moving/looking rows compared with duration; action
distribution dominated by movement `stop`, neutral yaw/pitch, no buttons and
hotbar `keep`; preview frames that barely change (remember preview only samples
up to 8 early frames); long spans where only trivial controls occur. What to do:
reject/needs follow-up with tags such as `afk` or `idle` if a large part of the
take is unusable; if only a short section is idle, decide by your dataset rules
and note it.

### Random flailing / meaningless inputs

**Advisory signal only; meaningfulness is not automatically detected.** Review
checks that actions are valid and consistent with controls, not that they are
sensible. The `rapid_yaw_flailing` alert fires when yaw reversals are frequent
enough, but periodic or short bursts of flailing may not alert.

Signals: a `rapid_yaw_flailing` WARN alert; high activity with conflicting directions, constant yaw/pitch swings
between extremes, jump/dig/place spam with little purposeful movement or
building, erratic preview changes, or actions that do not respond to the
environment. What to do: reject or follow-up with tags such as
`random-flailing`, noting what you saw.

### Macros / automated spam / input injection

**Advisory signal only; automation is not automatically detected.**
Human-looking metadata or valid action rows do not prove a human produced them.
The `repetitive_action` alert can flag a long identical-action run, but it says
nothing about how inputs were produced and can false-positive on legitimate
repetitive work.

Signals: a `repetitive_action` WARN alert; action sequences repeating identically or at perfectly regular
intervals; robotic loops such as jump→move→dig→place repeated for long
stretches; constant hotbar cycling; identical action counts/durations across
takes; movement that never reacts to obstacles; impossible precision. Compare
the action bars, stats and (when needed) raw row sequences across takes from the
same contributor. What to do: reject confirmed automation/macro spam (tags
`macro-spam`, `automation`) or request follow-up if uncertain.

### Fast repeated resets / reset farming

**Advisory signal only; resets are not automatically detected.** Review checks
tick order within a take and flags large position jumps (`position_jumps` at 3
or more jumps over 64 blocks) and frequent dimension changes
(`frequent_dimension_changes` at 10 or more), but it does not know whether the
player is resetting the world, restarting, teleporting back or farming the same
short start segment.

Signals: a `position_jumps` or `frequent_dimension_changes` WARN alert; many short takes from the same contributor, notes mentioning resets;
raw `pos`/inventory jumping back to the same starting state; repeated identical
starts or rapidly repeating loops; sudden position discontinuities inside rows
without explanation. What to do: reject/follow-up with tags such as `fast-reset`
or `repeated-reset`; do not accept a pile of near-identical fresh-start takes as
varied data.

### Copied or reused takes (near-duplicates)

**Exact duplicates are automatic; near-copies are a manual-review check.**
Review's ledger catches identical ZIP SHA-256, `bundle_id`, `take_uid` or shard
SHA-256 only within the same local ledger. Re-exporting the same play with new
metadata, timestamps or IDs, editing one row, or submitting a lightly modified
copy will **not** be detected automatically.

Signals: compare duration, row counts, action distribution, preview frames and
stats against earlier takes from the same contributor; identical or near-
identical sequences in raw rows; the same recording submitted twice under
different names/contributors; metadata suspiciously edited. What to do: check
existing ledger entries first, then reject/follow-up with tags such as
`copied-take` or `reused-take`.

### Malformed, truncated or tampered bundles

**Automatically detected (blocks Accept).** Typical signals in Review:
`Scan failed`, a blocked checklist, `manifest.json` hash mismatch, listed file
missing, unlisted extra file, wrong format/version, missing required document,
consent/license mismatch, `finalized: false`, contiguous-shard numbering error,
row/action/view/vox16 validation errors, report/manifest summary disagreement,
tick gaps not explained by `meta.dropped`, invalid ZIP/folder entries or caps
exceeded, or a mismatched sibling `.sha256`. What to do: reject or ask for
follow-up/re-export with a note and tags such as `truncated`, `malformed` or
`hash-mismatch`. Do not hand-edit the ZIP to make checks pass.

### Privacy leaks and other warning-only issues

Critical leak findings block Accept, but warnings do not. Also inspect manifest
not-first warnings, missing/privacy redaction warnings, missing sibling
`.sha256`, non-UTF-8 rows, and metadata unexpected-field warnings. If a bundle
looks like it contains personal information, paths, player names or unredacted
text, treat it as polluted: reject or follow-up, tag `privacy-leak`, and do not
share it. Leak scanning is heuristic and covers manifest, metadata, notices,
validation report and shards, but can still miss novel encodings or unusual
fields.

## 9. From Review to training

Ferncove Trainer and Studio are not part of this public repository yet; the
hand-off below describes the expected flat-take layout for when they are
released. Accepted copies are organized for safe keeping, not directly readable
by the trainer:

- **ZIP input:** the accepted copy contains the original ZIP under
  `accepted\<bundle_id>\bundle\<original-name>.zip` (and its `.sha256` if
  present). Extract it to a working folder, then use the extracted `take`
  folder.
- **Folder input:** the accepted copy contains the allowlisted files, so the
  take folder is `accepted\<bundle_id>\bundle\take\`.
- The trainer expects a **flat take directory** containing `meta.json` and
  numbered `*.jsonl` shards directly (not a ZIP, not a bundle root).

Keep accepted bundles, raw originals and future training/eval splits separate
from the code repository. The expected future hand-off commands are:

```powershell
.\ferncove.exe dataset check --dir <take-folder> --json
.\ferncove.exe dataset split --take <take-folder> `
  --train-out <fresh-train-folder> --eval-out <fresh-eval-folder> --holdout-frac 0.1 --json
```

`dataset split` never modifies its source and writes disjoint train/eval
outputs. Keep all takes from a contributor in the same split side, and never
select a final model on held-out/eval frames. See [`DATA.md`](DATA.md) and
[`DATASETS.md`](DATASETS.md) for details and the external dataset policy.
The detailed Review implementation reference is `apps/reviewer/README.md`
(packaged as `README.md` in the Review ZIP).

## 10. Notes and tag conventions

Notes and tags are for humans reviewing the local ledger. They are stored only
in the state folder, never inside the bundle and never uploaded. Limits: notes
up to 4000 characters; up to 32 tags, each up to 64 characters (trimmed,
empty entries dropped, duplicates removed). In the GUI separate tags with
commas; on the CLI repeat `--tag`. Review does not enforce a vocabulary, but
these conventions keep a team consistent:

- Use short, lowercase, hyphenated tags such as `clean`, `survival`,
  `long-take`, `short-take`, `needs-second-opinion`, `awaiting-reupload`,
  `afk`, `idle`, `random-flailing`, `macro-spam`, `automation`,
  `intentional-death`, `suicide-farming`, `repeated-deaths`, `fast-reset`,
  `reused-take`, `copied-take`, `privacy-leak`, `malformed`, `truncated`,
  `hash-mismatch`, `duplicate`, `group-conflict`, `low-view-coverage`.
- Use one concern per tag; put the explanation in the note. A good note says
  what you observed, why you made the decision, and what would change it (for
  example “Rejected: hp drops to 0 and respawn repeats 14 times in 8 minutes;
  contributor confirmed farming deaths.”).
- Do not put personal data, secrets or raw leaked strings in notes or tags.
- Prefer rejecting/follow-up over accepting with an unresolved issue tag. Tags
  are documentation, not an automated block or a quality score.
- Set the `train` or `eval` group for a contributor once and keep it consistent;
  use `none` while undecided. Group conflicts block Accept.

## 11. FAQ and troubleshooting

**The Accept button is disabled / says BLOCKED.**
Read the blockers and checklist details. Accept is refused while any blocker
exists, and in the GUI you also need a fresh scan of the selected entry. You can
still record Reject, Needs follow-up or Pending. Do not try to bypass automated
checks; ask the contributor for a clean bundle or reject it.

**I selected a recent bundle but the decision buttons are disabled.**
Stored ledger entries do not include the full scan result. Click **Re-scan
selected source**; if the source is missing (*Source path is not available*),
open the bundle again from its current location. Use the same state folder so
the ledger can match it.

**Scan failed / the bundle will not open.**
The file may be corrupted, truncated, missing required files, over the safety
caps (2000 entries, 16 GiB total, 4 GiB per file), or not a supported bundle
format/version. Keep the original unchanged; ask the contributor to re-export.
Try the extracted folder only if it came from a trusted extraction of the same
bundle, and check that sibling `.sha256` matches if present. Do not edit the ZIP
by hand.

**Sibling `.sha256` is missing, malformed or mismatched.**
Absent is informational for ZIPs (folder input is not applicable). Malformed or
mismatched fails verification and blocks Accept — the ZIP was changed or
corrupted in transit. Get the matching ZIP and `.sha256` pair from the
contributor. Do not regenerate the sidecar to force a pass.

**The GUI shows `Ledger error: ...`.**
A corrupt or unsupported `review-state.json` is never silently overwritten.
Stop and back up the whole state folder. Restore a known-good backup, or start
a separate state folder with `--state-dir` for investigation. Do not delete
`decisions.jsonl` if you need the decision history. Avoid running GUI and CLI
decisions on the same state folder at once.

**A duplicate or group conflict blocks Accept.**
The ledger already has a non-rejected entry with the same ZIP SHA-256,
`bundle_id`, `take_uid` or overlapping shard hash, or the same contributor is
assigned to the other group. Rejected entries are history only and do not block
or pin a contributor's group, so reject a bad upload and accept the corrected
re-export. Accept only one copy of the same data, and keep each contributor in
one group (`train` or `eval`). If one of the entries was mislabeled, decide the
correct group/dedup outcome deliberately; if unsure, use follow-up.

**Can I accept a bundle with warnings?**
Warnings (including advisory `data_quality` alerts) do not block Accept, but do
not ignore them. Inspect privacy redaction warnings, manifest-not-first
warnings, leak warnings and gameplay-quality alerts; if anything suggests
personal data, damaged data or polluted gameplay, use Reject or Needs follow-up
instead. Blockers always prevent Accept.

**I made a mistake with a decision. Can I undo it?**
Re-scan the bundle and record the corrected decision; `decisions.jsonl` keeps an
append-only history of every decision. Review has no delete/undo button and
never deletes or overwrites an accepted copy. Rejecting an entry removes it from
duplicate/group blocking, so a corrected re-export can then be accepted. If an
earlier accepted copy must not be used, record the new decision in the ledger
and handle the old copy outside Review according to your data policy.

**Why is the preview blurry/abstract and why only a few frames?**
It is a 48×27 coarse semantic block view, not a screenshot or video, and Review
previews only the first up to 8 decoded eye frames. It describes block/entity
categories and distances and is intended as a quick sanity check, not full
playback. Use the action bars, stats and manual review for broader judgment.

**Does Review upload, delete or modify anything?**
No. Review has no network code and never deletes or modifies the original
bundle. Decisions, notes, tags, ledger files and optional accepted copies are
written only under the state folder on your PC.

**Can Review detect AFK, suicide farming, macros, random flailing or copied
takes?**
Not reliably. Review automates file/integrity checks, validation, exact leak
patterns, exact-hash/ID dedup/group checks and **advisory** heuristics for
frequent deaths, long idle stretches, repetitive actions, rapid yaw flailing,
large position jumps and frequent dimension changes. Those alerts are WARN-only
and never block Accept; they can miss subtle, short or slow bad play and cannot
judge intent or prove human input. Near-copied or reused takes are not detected
beyond exact hashes/IDs. Those issues remain manual-review checks - see
[Advisory quality signals and manual red flags](#8-advisory-quality-signals-and-manual-red-flags) -
and the human reviewer must reject or follow up on them.

**How do I use an accepted bundle for training?**
Training tools are not part of this public repository yet. When they are
available, Review's accepted copy is not directly readable by a trainer when
you reviewed a ZIP: extract the accepted ZIP into a folder, find the folder
containing `meta.json` and the numbered shards, and pass that take folder to
the trainer. See [From Review to training](#9-from-review-to-training).

**Where is the data folder / how do I share a ledger?**
State defaults to `%LOCALAPPDATA%\Ferncove\Review\`. Review is single-user local
software with no built-in sync or locking; use one state folder per reviewer
and avoid concurrent GUI/CLI writes. Back it up if the ledger matters.

**Where can I read more?**
[`DATA.md`](DATA.md) for bundle formats, redactions and the future training
hand-off; [`DATASETS.md`](DATASETS.md) for the no-GitHub-datasets policy and
external hosting plan; [`ARCHITECTURE.md`](ARCHITECTURE.md) for the system
overview; and `apps/reviewer/README.md` (packaged as `README.md` in the Review
ZIP) for the detailed implementation reference.
