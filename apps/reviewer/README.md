# Ferncove Review

Local desktop + command-line reviewer for contributor bundles produced by the
Ferncove Recorder (`ferncove-bundle` v1 ZIPs, plus legacy
`miniagi-collector-bundle` v1). It verifies bundle integrity, independently
validates a documented subset of the recorded take, scans for leaks and
duplicates, computes advisory gameplay-quality signals, shows a coarse semantic
preview of the eye frames, and records local decisions.

Everything is local: **the reviewer never uses the network, never uploads, and
never modifies the input bundle.** It is a decision aid, not a legal
certification.

The product name is `Ferncove Review`; all user-facing brand strings and the
default state folder derive from `src/brand.rs`.

## Building and testing

```powershell
cd apps\reviewer
cargo build --release --offline      # -> target\release\ferncove-review.exe
cargo test  --release --offline      # unit + integration tests
```

On this PowerShell harness cargo may print `exit code 1` for a successful run
because cargo writes progress to stderr. Trust the final `Finished` /
`test result: ok` lines.

The current suite has **55 library unit tests + 9 integration tests = 64
passing tests** (plus 0 binary and 0 doc-tests). The crate has no dependency on
the GPU, Luanti, `refweights`, `datasets`, `data` or the original Python
reference; it only reads the bundle path handed to it. Tests
build self-contained synthetic bundles in memory via `src/fixture.rs`, plus the
small static synthetic Recorder-export golden fixture under
`tests\fixtures\recorder-export\` (not gameplay data), and need no external
data.

## Launching

```powershell
# Desktop GUI at 900x600 (default when no arguments are given)
.\target\release\ferncove-review.exe
.\target\release\ferncove-review.exe gui --state-dir C:\temp\review-state

# Help (only top-level; `help` with no extra arguments is also accepted)
.\target\release\ferncove-review.exe --help
```

The GUI opens at 900x600 and provides:

- **Open bundle ZIP…** / **Open extracted folder…** (native file dialog via
  `rfd`), scanned on a background thread so the window stays responsive.
- **Recent bundles** sidebar read from the ledger (`review-state.json`), with
  decision badge, bundle id, row count, eligibility and an advisory quality
  alert count when non-zero, plus a **Re-scan selected source** button. If the
  original source path has disappeared, the stored ledger record is shown
  read-only and the UI explains that a fresh scan is needed before recording
  decisions. A corrupt ledger shows an error instead of being silently
  overwritten.
- **Fresh-scan gating**: starting a scan, a failed or disconnected scan,
  selecting another ledger entry, or reloading the ledger clears the previous
  scan outcome. Decision controls (note, tags, group, accept-copy checkbox and
  all four buttons) are disabled while a scan is running, while the ledger has
  a load error, or when no fresh scan is loaded for the selected entry.
- **Checklist** of verification, independent validation, report consistency,
  leak-scan, dedup and advisory `data_quality` results with `PASS` / `FAIL` /
  `WARN` / `INFO` labels, expandable error/warning/disagreement lists. The
  `data_quality` row is `WARN` when heuristic alerts exist and never `FAIL`.
- **Leak findings** (severity, category, file:line, safe description — never the
  raw leaked text) and **duplicate / train-eval leakage warnings**.
- **Coarse semantic block view (not a screenshot)**: the first up to 8 eye
  frames decoded from the 48x27 `rle2_v1` view. Cells use 25 distinct muted
  block colours with distance shading, dark misses, and bright entity
  highlights; hover a cell to see its block/entity and distance. Prev/Next
  buttons switch frames.
- **Action distribution** bars for movement (`stop/forward/back/left/right`),
  yaw step (`-4..+4`), pitch step (`-2..+2`), button bit counts
  (`jump/sneak/sprint/dig/place`) and hotbar slot (`keep/slot 1..9`), plus rows,
  ticks, duration, shards, eye/cube coverage, full-state coverage, dropped and
  state/write errors, tick gaps, moving/looking/action row counts, bytes and
  projected 10 h size, inventory stack/item counts, entity types and palette
  ids seen.
- **Gameplay quality signals (advisory only)**: dead/death, idle, action
  repetition, yaw reversal, position jump and dimension change counters plus
  any heuristic alerts. These never block acceptance.
- **Decision controls**: local note, comma-separated tags, candidate group
  (`none` / `train` / `eval`), optional **Copy original to accepted/**, and
  Accept / Reject / Needs follow-up / Pending buttons. **Accept** is disabled
  unless the freshly loaded scan is accept-eligible, and every blocker is
  listed.

## CLI

```
ferncove-review                                                     open GUI
ferncove-review gui [--state-dir DIR]                               open GUI with state override
ferncove-review scan <bundle.zip|dir> [--state-dir DIR] [--json]    verify/validate/leak-scan/dedup; record in ledger
ferncove-review decision <bundle> accept|reject|followup|pending [options]
ferncove-review list [--state-dir DIR] [--json]                     list ledger entries
ferncove-review --help                                              usage
```

`decision` options:

| Option | Meaning |
|---|---|
| `--note TEXT` | Local note stored in `review-state.json` and `decisions.jsonl` (truncated to 4000 characters). `--note ""` or `--note=` clears a stored note. |
| `--tag TAG` | Local tag (non-empty, trimmed, at most 32 tags × 64 characters); may be repeated. |
| `--group train\|eval\|none` | Candidate split used for train/eval leakage checks; `none` clears an existing group. |
| `--accept-copy` | With `accept` only: copy the original bundle to `<state-dir>/accepted/<bundle_id>/` (never overwrites). |
| `--state-dir DIR` | Override the state folder. |
| `--json` | Print the recorded event as JSON. |

Both `--flag value` and `--flag=value` are accepted. For every value-taking
option except `--note`, an empty value is rejected; an option-like token
(leading `-`, other than `-` itself) is never consumed as an option value. Use
the `--flag=value` form when a value starts with `-` (for example
`--note=-draft`). `--help` / `-h` / `help` are accepted only at top level; a
trailing `--help` on a subcommand is a usage error. Unknown flags, unknown
subcommands, missing values and extra positional arguments print an error to
stderr and exit with code **2**.

Exit codes:

- `scan`: `0` when the scan completed (even if the bundle is not eligible —
  inspect `eligibility.accept_eligible` / the blocker list), `1` on I/O, corrupt
  ledger or archive errors, `2` on usage errors.
- `decision`: `0` on success, `1` when refused (ineligible `accept`, duplicate
  or train/eval conflict, accepted copy already exists, scan failure, corrupt
  ledger), `2` on usage errors.
- `list`: `0` even when the state folder does not exist yet (empty ledger), `1`
  on corrupt ledger, `2` on usage errors.

`decision` re-scans the bundle first, so an `accept` always uses current hashes,
validation, leak findings and duplicates. `scan` records/updates the ledger
entry (rescanning the same artifact keeps its decision, note, tags and group);
`scan_bundle(..., record = false)` is available through the library for
read-only scans.

Human-readable scan output prints `ELIGIBILITY`, `CHECKLIST`,
`INDEPENDENT VALIDATION`, `GAMEPLAY QUALITY SIGNALS (advisory only, never
blocks acceptance)`, `LEAK SCAN`, `DUPLICATE / LEAKAGE CHECK`, sample findings,
ledger info, `NEXT STEPS` and `Validator scope:`. `list` also shows advisory
quality alert counts when non-zero.

JSON output shapes:

- `scan --json` prints the `ScanReport` (see below).
- `decision --json` wraps `{state_file, decisions_file, accepted_copy_path,
  event}`.
- `list --json` prints the persisted `ReviewState` document.

### CLI examples

```powershell
# Scan a ZIP and emit pure JSON on stdout
.\target\release\ferncove-review.exe scan C:\bundles\bundle.zip --state-dir .\state --json

# Scan an extracted folder with human-readable output
.\target\release\ferncove-review.exe scan C:\bundles\extracted --state-dir .\state

# Accept a clean bundle, tag it for training and keep an accepted copy
.\target\release\ferncove-review.exe decision C:\bundles\bundle.zip accept `
    --note "clean take" --tag train-ok --group train --accept-copy --state-dir .\state

# Reject with a note, then clear the note via an explicit empty value
.\target\release\ferncove-review.exe decision C:\bundles\bundle.zip reject --note "bad hashes"
.\target\release\ferncove-review.exe decision C:\bundles\bundle.zip pending --note ""

# Follow-up / pending
.\target\release\ferncove-review.exe decision C:\bundles\bundle.zip followup --note "asks for re-export"
.\target\release\ferncove-review.exe decision C:\bundles\bundle.zip pending

# List the ledger
.\target\release\ferncove-review.exe list --state-dir .\state
.\target\release\ferncove-review.exe list --state-dir .\state --json
```

## What a scan does

### 1. Safe open and manifest verification (`src/bundle.rs`)

- Accepts a ZIP file or an already-extracted folder. ZIPs are extracted only
  into a transient cache folder under `<state-dir>/cache/scan-*` (falling back
  to a system temp folder if the cache cannot be created; removed after the
  scan); folders are read-only on disk.
- Default caps (`Limits` in `src/bundle.rs`; sized for 10+ hour gameplay takes
  with hundreds of ~2000-tick shards; tests lower them): **2000 archive/folder
  entries**, **16 GiB total uncompressed**, **4 GiB per file**. Manifest and
  JSONL reads are additionally capped (16 MiB manifest, 4 MiB meta, 16 MiB
  `validation/report.json`, 1 MiB JSONL line).
- Path rules: relative forward-slash paths only; rejects absolute paths, drive
  letters, `..` components, backslashes, NUL, colons, control characters,
  empty/duplicate names, symlinks/reparse points, encrypted entries,
  unsupported compression and any path outside the allowlist:
  `manifest.json`, `LICENSE.txt`, `PRIVACY.txt`, `README.txt`,
  `THIRD-PARTY.txt`, `take/meta.json`, `take/<number>.jsonl`,
  `validation/report.json`. A zero-byte directory entry is tolerated only for
  `take/` and `validation/`; files nested unexpectedly are rejected.
- `manifest.json` not being the first ZIP entry is a **warning**, not a fatal
  error (reported as a `WARN` check and in `verification.warnings`).
- Verifies manifest format `ferncove-bundle` (or legacy
  `miniagi-collector-bundle`) and version 1, `bundle_id`, `take.take_uid`,
  `contributor.id`, `take/meta.json` cross-check of `take_uid`, every listed
  file's byte count and SHA-256, missing listed files, extra unlisted files,
  required files/notices (`take/meta.json`, at least one shard,
  `validation/report.json`, `README.txt`, `LICENSE.txt`, `PRIVACY.txt`,
  `THIRD-PARTY.txt`), consent version/scope (`consent.scope` must include
  `"training"`)/`accepted_at_utc`/`text_sha256`, `license.id`
  (`Ferncove-Data-Grant-1` or legacy `MiniAGI-Data-Grant-1`),
  `consent.text_sha256 == license.text_sha256 == sha256(LICENSE.txt)`, and
  privacy declarations (`contributor.display_name_included`,
  `included.display_name`, `included.notes`, `included.chat`,
  `included.logs`, `included.world` and `take.world_id_included` must not be
  true).
- Optional sibling `<zip>.sha256` sidecar: checked when present
  (`match` / `mismatch` / `malformed` / `unreadable`); absent is informational;
  mismatch, malformed or unreadable sidecar invalidates verification (fail
  closed). A matching sidecar naming a different file is a warning. The
  sidecar is not used for folder inputs (`not_applicable`).
- Fail closed: any verification error makes the bundle invalid and accept
  ineligible. Raw bundle bytes and mtimes are never modified.
- Performance: ZIP extraction and archive SHA-256 run concurrently in
  streaming 256 KiB buffers (the ZIP is decompressed once, not twice); folder
  hashing uses the same streaming buffer; ZIP entry lookup is a linearly
  advancing cursor.

### 2. Independent validation (`src/validate.rs`)

A clean-room subset re-implementation of schema-2 recorder/take checks. It does
**not** invoke the agent's validator binary and does not check every field in a
row (see the explicit coverage list below).

What it checks:

- `take/meta.json` (capped read, UTF-8 BOM stripped): must exist, parse as a
  JSON object; `schema == 2`; non-empty `take_uid`; if `take` is present and
  non-empty it must equal `take_uid`; non-empty `quality`; unsigned integer
  `ticks`, `dropped`, `shards`, `write_errors`, `state_errors`; finite
  `tick_hz` (positive, otherwise defaults to 20), `eye_hz`, `vox16_hz`;
  `finalized` boolean and not `false`; reads `recovered` as a bool (default
  false; non-bool values are not error-checked).
- Shards: enumerates numeric `take/*.jsonl` shards, sorted numerically; shard
  numbering must start at 1 and be contiguous (reports the first gap); warns
  when `meta.shards` disagrees and `write_errors == 0`; streams every line with
  a 1 MiB cap. Validation and fused leak scanning run per shard in parallel
  (`std::thread::scope`), with all results merged in deterministic numeric
  shard order.
- Row checks (per non-empty line): must parse as a JSON object; authored hint
  fields `task`/`goal_dir`/`goal_dist` must be absent/null; `v == 2`;
  `tick` unsigned integer > 0; global tick monotonicity (duplicate tick / tick
  went backwards errors across shards) and tick gaps counted (gap ticks must
  equal `meta.dropped` or produce an error when > 0; explained gaps are a
  warning); finite `pos.x`/`pos.y`/`pos.z` and finite `hp`; `controls` must be
  null/absent or an object; `dyaw`/`dpitch` finite numbers (null/absent treated
  as 0); `action` object with integer `mv`/`yaw`/`pitch`/`hotbar`/`buttons`
  in ranges `mv 0..=4`, `yaw 0..=8`, `pitch 0..=4`, `hotbar 0..=9`,
  `buttons 0..=31`; action must agree with the derived controls (`up/down/
  left/right`, `jump/sneak/aux1` or `sprint`/`dig`/`place`, `dyaw`/`dpitch`
  mapped to steps); slot alignment (`hotbar9` on the following row must match
  the previous valid action's non-zero hotbar, or its previous `hotbar9` when
  zero). `sprint` and `aux1` are equivalent for the sprint button bit, and
  `sprint` alone counts as non-idle for quality signals.
- `inventory_v2` (when present and non-null): must be an object;
  `main_size` 0 or 36; `craft_size` 0 or 9; `main`, `craft`, `armor`, `offhand`
  and `hand` each absent/null or an array; each stack must be an object with
  non-empty `item` and `count > 0`; `main`/`craft` slot must be `1..=size` when
  their size is non-zero (`armor` 1..=5, `offhand`/`hand` 1..=1). Stack/item
  names are tracked for the report.
- `view` (when present and non-null): validated with an allocation-free fast
  path that expands no grids; the first 8 frames are additionally decoded for
  the preview. Contract: JSON object; `tick` unsigned integer (default 0);
  `encoding == "rle2_v1"`; `cells == 1296`; `dim == [48, 27]`;
  `center == [24, 14]`; finite `range` with `0 < range <= 512` rounding to
  positive reach; `entities` absent/null or an array of at most 256 objects
  with optional string `name`; `id_runs` and `dist_runs` arrays of
  non-negative `[count, value, ...]` integer pairs summing to 1296; non-empty
  id runs within `0..=25 + entities.len()` (0 miss, 1..=25 blocks, 26+ entity
  index); non-empty distance runs `<= round(range * 4)`. `view_tick` must
  equal `view.tick`; a non-null `view_tick` without `view` is an error.
- `vox16` (when present and non-null): object; `dim` in `1..=64`; `runs` an
  even-length array of non-negative integer `[count, id]` pairs whose counts
  sum to `dim^3` without overrun; a non-zero `vox16.tick` must match
  `vox16_tick`; a non-null `vox16_tick` without `vox16` is an error.
- **Not validated by this reviewer**: `vel`, `look_dir`, breath/hunger,
  `server_tick`, `t_us`, `br_tick`, `br_connected`, `br_flags` (except
  `dead` used as a quality hint), `br_dimension` (except as a quality hint),
  `br_gamemode`, `br_target`, `wielded`, `wield_index`, `hotbar` outside the
  action tuple, arbitrary extra keys, or upstream `dataset check` warning
  policy. A bundle can pass this validator while carrying odd values in those
  fields.
- Error storage is bounded: the first 200 error strings are kept; dropped
  errors are counted in `errors_dropped` and included in totals.
- Recomputes stats: rows, ticks (highest tick), duration, view/cube/full-state
  percentages, dropped/state/write errors from meta, tick gaps, moving/looking/
  jump/dig/place/slot row counts, bytes (`take/*.jsonl` file sizes),
  bytes/row, projected 10 h size, quality string, palette ids, entity/item
  types (tracked up to 4096 types), inventory stacks, action histogram
  including distinct action codes, and the first 8 preview frames for the GUI.
- Compares recomputed values against `validation/report.json`
  (`passed`, `quality`, `rows`, `ticks`, `duration_s`, `view_pct`, `cube_pct`,
  `view_state_pct`, `dropped`, `state_errors`, `write_errors`, `errors`,
  `warnings`, `bytes`), `manifest.validation` (same numeric/boolean fields
  except `quality`/`rows`/`ticks`), and `manifest.take` (`take_uid`,
  `quality`, `duration_s`, `rows`, `ticks`, `recovered`,
  `world_id_included == false`). Floats use a 1e-6 relative tolerance; any
  disagreement is listed in `validation.consistency.disagreements`. `passed`
  requires no validation errors, `rows > 0`, `ticks > 0`, and zero
  disagreements.
- Slightly stricter than the upstream checker where safety requires it: row
  `v == 2`, finite `pos`/`hp`, integer action fields, non-empty `take_uid` and
  `quality`, `take == take_uid`, `finalized != false`.

### 3. Advisory gameplay-quality signals (`validation.quality_signals`)

These are additive, derived only from existing schema-2 row fields during the
same validation pass, and are **advisory only**: they never alter `passed`,
`validation.errors`/`warnings`, `eligibility`, blockers or acceptance. Old
states/reports without the field deserialize with zero/empty defaults
(`#[serde(default)]`), and schema versions are unchanged (`ScanReport`
`report_schema = 1`, `ValidationReport` is embedded, ledger `schema = 1`).
Missing optional fields contribute zero and never trigger an alert by themselves.

Counters:

| Field | Meaning |
|---|---|
| `dead_rows` | Rows with `br_flags.dead == true` or finite `hp <= 0`. |
| `death_events` | Dead rows whose previous row was alive; a dead first row counts as one event. Merged in shard order. |
| `idle_rows` | Rows with all nine movement/interaction controls false, `abs(dyaw) <= 1e-9`, `abs(dpitch) <= 1e-9`, and action `hotbar` absent or 0. |
| `longest_idle_run` | Longest consecutive run of idle rows (across shards). |
| `action_change_rows` | Transitions between consecutive valid-action rows whose five-field action tuple differs (invalid/missing-action rows are skipped; ordered across shards). |
| `longest_same_action_run` | Longest run of identical valid-action tuples. |
| `yaw_reversals` | Sign changes of non-zero `yaw - 4` steps between valid-action rows; zero/centre yaw steps are ignored; merged across shards. |
| `position_jumps` | Consecutive rows with finite `pos` (a missing/non-finite `pos` breaks the chain) whose 3-D Euclidean displacement is strictly greater than 64 blocks. |
| `dimension_changes` | Changes of `br_dimension` between consecutive rows that both carry it (missing/non-string breaks the chain). |

Deterministic alerts (`code`, `message`) in this fixed order:

| Code | Trigger |
|---|---|
| `frequent_deaths` | `death_events >= 3`, or `rows >= 100` and `dead_rows >= 5%` of rows. |
| `long_idle_stretch` | `longest_idle_run >= 200`, or `rows >= 200` and `idle_rows >= 25%` of rows. |
| `repetitive_action` | `valid_action_rows >= 200` and (`longest_same_action_run >= 90%` of valid-action rows, or at most 1 distinct action code). |
| `rapid_yaw_flailing` | `rows >= 200` and `yaw_reversals >= 50%` of rows. |
| `position_jumps` | `position_jumps >= 3`. |
| `frequent_dimension_changes` | `dimension_changes >= 10`. |

The `data_quality` checklist row is `PASS` when there are no alerts and `WARN`
otherwise; it is never `FAIL`. `EntryStats.quality_alerts` stores the alert
count for the sidebar/list (additive, serde default 0). Thresholds are
heuristics chosen to avoid flagging a clean 24-row fixture and a 72k/720k-row
synthetic fixture (whose periodic yaw reversals stay just under 50% of rows);
they are not ground truth and may false-positive or miss low-rate patterns.

### 4. Leak scan (`src/leaks.rs`)

Scans `manifest.json`, `take/meta.json`, the four notices (`README.txt`,
`LICENSE.txt`, `PRIVACY.txt`, `THIRD-PARTY.txt`), `validation/report.json` and
every numeric `take/*.jsonl` shard.
Findings report only severity, category, file:line and a safe description;
matched raw values are never included in the report or UI. Up to 500 findings
are stored, sorted by `(file, line, category)`; `critical_count` /
`warning_count` cover all unique findings (deduplicated per file+line for rows,
per file for line-less structural findings) and `findings_dropped` counts those
beyond the display cap. `clean` means `critical_count == 0`.

- Text patterns on raw lines (manifest, meta, notices, validation report, row
  lines): Windows drive-letter absolute paths, `Users\` / `Users/`, `AppData`
  (ASCII case-insensitive, as a path segment so `%LOCALAPPDATA%` in a notice is
  not flagged), and `player:` entity references.
- Row structure (on the already-parsed JSON object from validation): top-level
  `name` (critical); nested `name` (critical) except the allowed paths
  `wielded.name`, `br_target.name`, `view.entities[<n>].name`; `note`/`notes`,
  `task`, `goal_dir`, `goal_dist`, any `t`, any `quality`, and `guid` at
  `br_target.guid` or `view.entities[<n>].guid` (all critical). Non-object or
  unparseable rows fall back to raw `"name"`, `"note"`, `"notes"`, `"task"`,
  `"goal_dir"`, `"goal_dist"`, `"t"`, `"quality"` and `"guid"` key patterns.
  Non-UTF-8 row lines produce a `non_utf8_row` warning
  (not scanned for text/keys); over-long lines are skipped (the validator fails
  them).
- Take metadata: raw text patterns line-by-line; when JSON parses as an object,
  walks all keys and flags forbidden keys (`name`/`display_name`/`player`/
  `player_name`/`alias`/`author`/`email`, `note`/`notes`, `started`/`ended`/
  `t`/`timestamp`/`created_at`/`wall_clock`, `session_id`/`world_id`,
  `task`/`goal_dir`/`goal_dist`), checks opaque-token shape for
  `take`/`take_uid`/`quality`/`quality_source`, checks free-text shape for
  `convention`/`bridge_obs`, flags `pilot-` prefixes and person-name-looking
  strings in any string value, and warns on unexpected keys or value types.
  Unparseable meta falls back to raw forbidden-key patterns for every forbidden
  metadata key (`name`, `display_name`, `player`, `player_name`, `alias`,
  `author`, `email`, `note`, `notes`, `started`, `ended`, `t`, `timestamp`,
  `created_at`, `wall_clock`, `session_id`, `world_id`, `task`, `goal_dir`,
  `goal_dist`).
- Manifest: raw text patterns line-by-line; when JSON parses as an object, flags
  forbidden keys `name`, `note`, `notes`, `player`, `task`, `goal_dir`,
  `goal_dist`, `t` everywhere except the collector declaration blocks under
  `included.*`, `redactions.*` and `files[]` (so genuine collector manifests do
  not false-positive). Unparseable manifest falls back to raw key patterns for
  `name`, `note`, `notes`, `task`, `goal_dir`, `goal_dist`, `t`, `player`.
- Notices and `validation/report.json` are scanned for text patterns only
  (paths, `player:` references); JSON key heuristics are not applied to report
  fields such as `quality`.

### 5. Ledger, dedup and decisions (`src/ledger.rs`)

State folder (default on Windows `%LOCALAPPDATA%\Ferncove\Review\`, elsewhere
`$HOME/.local/share/Ferncove/Review`, temp folder as last resort; overridable
with `--state-dir`):

- `review-state.json` — latest-state snapshot (`schema: 1`), written to a
  sibling temp file, synced, and renamed into place. On Windows, if the rename
  cannot replace an existing file, the old file is moved to a sibling backup,
  the new file installed, and the backup removed (restored on failure). A
  missing file means an empty ledger; a corrupt or unsupported-schema file is
  an error and is never overwritten.
- `decisions.jsonl` — append-only one-JSON-object-per-line decision log.
- `accepted/<bundle_id>/` — optional accepted copy: `bundle/<original files>`
  plus `decision.json`; created with exclusive directory creation, so an
  existing accepted copy is **never overwritten**. On copy, the source bundle is
  untouched and copied files are re-hashed against the scanned digests; a
  failure cleans up the partial folder.
- `cache/` — transient extraction work folders, removed after each scan.

Ledger key: `zip:<zip bytes sha256>` for ZIPs, `folder:<content sha256>` for
folders (digest over all allowlisted files **except `manifest.json`**, order
independent). A rescan of the same artifact updates the same entry while
preserving its decision, note, tags, group and accepted-copy fields.

Duplicate / leakage checks compare against every *other* non-rejected ledger
entry. Entries with decision `rejected` are kept for history but ignored
entirely (no duplicate blockers and no contributor-group pinning), so a
rejected bad export can later be replaced by a corrected export:

- duplicate ZIP SHA-256 (`duplicate_bundle_sha256`),
- duplicate `bundle_id` (`duplicate_bundle_id`),
- duplicate `take_uid` (`duplicate_take_uid`),
- overlapping shard SHA-256 hashes (`overlapping_shards`),
- contributor train/eval conflict (`contributor_group_conflict`): if a
  contributor already has an entry in candidate group `train` (or `eval`),
  assigning a different group is blocked. Same group is allowed and reported;
  existing groups in use are listed.

All duplicate findings are blocking. Eligibility (`eligibility.accept_eligible`)
requires **all** of:

1. bundle verification passed (no errors, hashes valid),
2. independent validation passed (no errors and no summary disagreements),
3. zero critical leak findings,
4. `dedup.clean` (no blocking duplicate/shard/group finding).

Warnings and advisory quality signals do not affect eligibility.

Decisions: `pending`, `accepted`, `rejected`, `needs_followup` (CLI aliases:
`accept|accepted`, `reject|rejected`, `followup|needs_followup|needs-followup`).
Non-accept decisions are allowed for ineligible bundles; `accept` is refused
unless eligible, including under the proposed `--group`. Accepted copies are
single-use: a second `--accept-copy` for the same bundle id is refused.

`list` prints the ledger entries or, with `--json`, the full
`review-state.json` document. `list` on a missing state folder exits 0 with an
empty ledger.

## Preview contract

The preview is explicitly labelled **"Coarse semantic block view (not a
screenshot)"** (`brand::VIEW_LABEL`) in the GUI, CLI text and module docs. It is
a 48x27 grid of semantic cells decoded from `rle2_v1` view data:

- cell 0 = miss (dark `[13, 15, 21]`),
- codes 1..=25 = 25 distinct muted block palette colours, darkened with
  quantized distance (nearer = brighter),
- codes 26+ = entity index, highlighted from a bright entity palette.

It is **not** a screenshot and not pixels captured from the player's screen.

## JSON report (`scan --json`)

`ScanReport` (`report_schema = 1`) includes: `app`, `report_schema`,
`scanned_at_utc`, `source_path`, `source_kind`, `entry_key`, `bundle_sha256`,
`content_sha256`, `manifest_first`, `sibling_sha256`, `checks[]`,
`verification`, `validation`, `leaks`, `dedup`, `eligibility`
(`accept_eligible`, `blockers`), `preview_frames[]` (tick, view_tick, palette
ids, entity cell count, entity count), `ledger` (entry key, recorded/new entry,
previous decision/note/group) and `validator_scope`. Preview grids are
intentionally not duplicated in JSON; the GUI receives them from the same scan
in memory.

Additive fields relative to the original report/state contract:

- `validation.quality_signals` (`dead_rows`, `death_events`, `idle_rows`,
  `longest_idle_run`, `action_change_rows`, `longest_same_action_run`,
  `yaw_reversals`, `position_jumps`, `dimension_changes`, `alerts[]` with
  `{code, message}`), with `#[serde(default)]` for deserialization.
- A `checks[]` item with id `data_quality` (status `pass` or `warn`).
- Ledger `EntryStats.quality_alerts` (serde default 0). Existing schema-1
  `review-state.json` files without it load unchanged.

## Module map

| File | Responsibility |
|---|---|
| `src/brand.rs` | Central brand strings, state folder default, view label. |
| `src/util.rs` | SHA-256 streaming, UTC time, atomic-ish writes, capped line/string reading, BOM stripping. |
| `src/bundle.rs` | Safe ZIP/folder open, allowlist/caps, manifest + hashes + sibling `.sha256` verification. |
| `src/validate.rs` | Independent schema-2 subset validator, view contract, stats, action histogram, preview extraction, report/manifest consistency, advisory quality signals. |
| `src/leaks.rs` | Text/structure/meta/manifest leak categories and fused per-row leak scan. |
| `src/view.rs` | 48x27 `rle2_v1` RLE validation/decode/encode, palettes, preview frames. |
| `src/ledger.rs` | Atomic ledger, append-only decisions, dedup/leakage checks, accept-copy. |
| `src/scan.rs` | End-to-end scan orchestration shared by CLI and GUI. |
| `src/cli.rs` | Strict argument parser, help, text/JSON output, exit codes. |
| `src/gui.rs` | eframe/egui 900x600 desktop app. |
| `src/fixture.rs` | Self-contained synthetic bundle generator for tests/demos. |
| `tests/cli.rs` | End-to-end binary + library tests. |

## Limits and non-goals

- **Not legal certification**: passing every automated check does not establish
  consent validity, copyright/licence compliance, or dataset suitability; a
  human reviewer still decides. `READY TO ACCEPT` is a gate result, not an
  automatic decision.
- **Validator is a subset**: see the explicit coverage list above. It is not
  the agent validator binary and does not check every schema-2 field; passing
  it does not prove data quality.
- **Quality signals are heuristics**: thresholds are advisory and can miss
  subtle or low-rate behaviour and can flag legitimate unusual gameplay.
  They never affect eligibility/passed.
- **Preview is not a screenshot**: the 48x27 grid is a deterministic coloured
  rendering of semantic block palette ids, quantized distances and entity
  indices; it cannot verify visual pixels, UI, HUD or texture content.
- **No network access, no telemetry, no upload, no account system.**
- **Leak detection is heuristic**: pattern/key/heuristic rules can miss novel
  encodings, free text in unexpected fields not shaped like a name, non-UTF-8
  lines or unusual fallback keys; benign strings can false-positive. Leak
  findings never include raw values, so investigating one requires opening the
  bundle outside the reviewer.
- **No concurrency lock**: ledger writes are individually guarded against
  partial replacement, but there is no OS-level inter-process lock around
  read-modify-write. Run one reviewer process per state folder; simultaneous
  processes can lose updates.
- **No transaction across files**: a decision with `--accept-copy` creates the
  copy, then appends `decisions.jsonl`, then saves `review-state.json`. A
  failure between those steps can leave an accepted copy or an appended event
  not reflected in `review-state.json`; the copy directory is never overwritten,
  so a retry with `--accept-copy` is refused while the existing folder remains.
  Delete/repair state only with care; there is no journal/recovery command.
- **Folder inputs are not snapshotted**: folder files are hashed and then read
  again for validation/leaks; if a bundle folder is modified during a scan, the
  recorded digests and the analysed bytes can diverge. ZIP inputs are extracted
  once into the private cache before validation/leak analysis, but the archive
  hash and extraction run concurrently on the source file. Do not modify a
  bundle while it is being scanned.
- **Folder entry key excludes manifest**: `folder:<content sha256>` and the
  content digest are computed over payload files excluding `manifest.json`; a
  manifest-only edit does not change the entry key (it is still re-verified on
  each scan and can make the bundle fail verification).
- **Single-process UI**: decision writes, including optional accepted-copy
  hashing of a large bundle, run synchronously on the GUI thread and may pause
  the UI briefly; GUI runtime interaction is not covered by automated tests.
- **Resource caps**: oversized legitimate bundles fail closed (entry > 4 GiB,
  total > 16 GiB, > 2000 entries, line > 1 MiB, manifest > 16 MiB, meta > 4 MiB,
  report > 16 MiB). Folder scanning does not hash files concurrently across
  files; multi-GB takes take longer.
- **No persistent scan report cache**: only the compact ledger summary (stats,
  blockers, file/shard digests) and decisions/copies persist. The preview and
  full checklist for an old ledger entry require the source to still exist and
  a re-scan.
