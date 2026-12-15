# Ferncove Review

Local desktop + command-line reviewer for contributor bundles produced by the
Ferncove Recorder (`ferncove-bundle` v1 ZIPs, plus legacy `miniagi-collector-bundle` v1). It verifies bundle
integrity, independently validates the recorded take, scans for leaks and
duplicates, shows a coarse semantic preview of the eye frames, and records
local decisions.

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

Run the computer-use note for this workspace: PowerShell may print `exit code 1`
for a successful cargo run because cargo writes progress to stderr. Trust the
final `Finished` / `test result: ok` lines.

The crate has no dependency on the GPU, Luanti, `refweights`, `datasets`,
`data`, any AI host or the original Python reference; it only reads the bundle path handed to
it. Tests build self-contained synthetic bundles in memory via `src/fixture.rs`.

## Launching

```powershell
# Desktop GUI at 900x600 (default when no arguments are given)
.\target\release\ferncove-review.exe
.\target\release\ferncove-review.exe gui --state-dir C:\temp\review-state

# Help
.\target\release\ferncove-review.exe --help
```

The GUI opens at 900x600 and provides:

- **Open bundle ZIP…** / **Open extracted folder…** (native file dialog via `rfd`),
  scanned on a background thread so the window stays responsive.
- **Recent bundles** sidebar read from the ledger (`review-state.json`), with
  decision badge, bundle id, row count, eligibility and a **Re-scan selected
  source** button. If the original source path has disappeared, the stored
  ledger record is shown read-only and the UI explains that a fresh scan is
  needed before recording decisions. A corrupt ledger shows an error instead of
  being silently overwritten.
- **Checklist** of verification, independent validation, report consistency,
  leak-scan and dedup results with `PASS` / `FAIL` / `WARN` / `INFO` labels,
  expandable error/warning/disagreement lists.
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
| `--note TEXT` | Local note stored in `review-state.json` and `decisions.jsonl`. |
| `--tag TAG` | Local tag; may be repeated. |
| `--group train\|eval\|none` | Candidate split used for train/eval leakage checks. |
| `--accept-copy` | With `accept` only: copy the original bundle to `<state-dir>/accepted/<bundle_id>/` (never overwrites). |
| `--state-dir DIR` | Override the state folder. |
| `--json` | Print the recorded event as JSON. |

Both `--flag value` and `--flag=value` are accepted. Unknown flags, unknown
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

### CLI examples

```powershell
# Scan a ZIP and emit pure JSON on stdout
.\target\release\ferncove-review.exe scan C:\bundles\bundle.zip --state-dir .\state --json

# Scan an extracted folder with human-readable output
.\target\release\ferncove-review.exe scan C:\bundles\extracted --state-dir .\state

# Accept a clean bundle, tag it for later use and keep an accepted copy
.\target\release\ferncove-review.exe decision C:\bundles\bundle.zip accept `
    --note "clean take" --tag train-ok --group train --accept-copy --state-dir .\state

# Reject with a note
.\target\release\ferncove-review.exe decision C:\bundles\bundle.zip reject --note "bad hashes"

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
  into a transient cache folder under `<state-dir>/cache/` (removed after the
  scan); folders are read-only on disk.
- Default caps: **2000 archive entries**, **2 GiB total uncompressed**, **1 GiB
  per file** (`Limits` in `src/bundle.rs`; tests lower them). Manifest and JSONL
  line reads are additionally capped (16 MiB manifest, 4 MiB meta, 16 MiB
  report, 1 MiB JSONL line).
- Path rules: relative forward-slash paths only; rejects absolute paths, drive
  letters, `..` components, backslashes, NUL, colons, empty/duplicate names,
  symlinks, encrypted entries, unsupported compression and any path outside the
  allowlist: `manifest.json`, `LICENSE.txt`, `PRIVACY.txt`, `README.txt`,
  `THIRD-PARTY.txt`, `take/meta.json`, `take/<number>.jsonl`,
  `validation/report.json`. A zero-byte directory entry is tolerated only for
  `take/` and `validation/`; files nested unexpectedly are rejected.
- `manifest.json` not being the first ZIP entry is a **warning**, not a fatal
  error (reported as a `WARN` check and in `verification.warnings`).
- Verifies manifest format `ferncove-bundle` (or legacy `miniagi-collector-bundle`) and version 1,
  `bundle_id`, `take.take_uid`, `contributor.id`, `take/meta.json` cross-check
  of `take_uid`, every listed file's byte count and SHA-256, missing listed
  files, extra unlisted files, required notices (`README.txt`, `LICENSE.txt`,
  `PRIVACY.txt`, `THIRD-PARTY.txt`), consent version/scope, `license.id`,
  `consent.text_sha256`/`license.text_sha256` matching `LICENSE.txt`, and
  privacy flags (`display_name`, `notes`, `chat`, `logs`, `world` must be
  false).
- Optional sibling `<zip>.sha256` sidecar: checked when present
  (`match` / `mismatch` / `malformed`); absent is informational; a mismatch or
  malformed sidecar invalidates verification (fail closed).
- Fail closed: any verification error makes the bundle invalid and accept
  ineligible. Raw bundle bytes and mtimes are never modified.

### 2. Independent validation (`src/validate.rs`)

A clean-room subset re-implementation of the agent `dataset check` rules for
schema-2 rows plus the 48x27 `rle2_v1` view contract. It does **not** invoke the
agent's validator binary.

- Reads and checks `take/meta.json` (schema 2, `take`/`take_uid` consistency,
  `quality`, `ticks`, `dropped`, `shards`, `write_errors`, `state_errors`,
  `tick_hz`, `finalized != false`, no unexpected structural failure).
- Streams numeric `take/*.jsonl` shards line by line with a 1 MiB line cap.
- Row checks: `v == 2`, tick monotonicity / duplicate ticks / gaps vs dropped,
  `server_tick`, `t_us`, finite `pos`/`vel`/`look_dir`/`hp`, breath/hunger,
  bridge fields (`br_tick`, `br_connected`, `br_flags`, `br_dimension`,
  `br_gamemode`, `br_target`), inventory v2 (`inventory_v2`), held item
  (`wielded`, `wield_index`), `view_tick`/`view`, `vox16_tick`/`vox16`.
- Action ranges: `mv 0..=4`, `yaw 0..=8`, `pitch 0..=4`, `buttons 0..=31`
  (bits jump/sneak/aux1(sprint)/dig/place), `hotbar 0..=9`; all five fields must
  be integers. Action must agree with derived controls (`controls.up/down/...`),
  `dyaw`/`dpitch` and the hotbar slot transitions from `hotbar9`.
- View contract: `encoding == "rle2_v1"`, `cells == 1296`, `dim == [48, 27]`,
  `center == [24, 14]`, finite `range` up to 512, `id_runs`/`dist_runs` as
  non-negative `[count, value, ...]` pairs summing to 1296, cell codes within
  `0..=25+entities.len()` (0 miss, 1..=25 blocks, 26+ entity index), distances
  within `round(range * 4)`, entity table bounds.
- `vox16`: dim 16, run sum 4096, bounds, content map version, reasons.
- Slightly stricter than the upstream checker where safety requires it: row
  `v == 2`, finite `pos`/`hp`, integer action fields, non-empty `take_uid` and
  `quality`, `take == take_uid`, `finalized != false`.
- Recomputes stats: rows, ticks, duration, view/cube/full-state percentages,
  dropped/state/write errors, tick gaps, moving/looking/action rows, bytes,
  projected 10 h size, quality, palette ids, entity/item types, inventory
  stacks, action histogram, and the first 8 eye frames as preview data.
- Compares recomputed numbers against `validation/report.json`,
  `manifest.validation` and `manifest.take` (floats with 1e-6 relative
  tolerance) and records any disagreement. Passed requires no validation errors
  **and** zero summary disagreements.

### 3. Leak scan (`src/leaks.rs`)

Scans `manifest.json`, `take/meta.json` and every `take/*.jsonl` line. Findings
report only a category, file:line and safe description; matched raw values are
never included in the report or UI.

- Text patterns: Windows absolute paths, `Users\` paths, `AppData` paths,
  `player:` entity references (and the related `"name"`, `"note"`, `"task"`,
  `"goal_dir"`, `"t":` patterns).
- Row structure: top-level/nested `name` outside allowed locations (`view.entities[].name`,
  `wielded.name`, `br_target.name`), `note`/`notes`, `task`, `goal_dir`,
  `goal_dist`, wall-clock `t`, row-level `quality`, entity `guid`.
- Take metadata: forbidden keys (`name`/`display_name`/`player`/`alias`/`author`/`email`,
  `note(s)`, `started`/`ended`/`t`/`timestamp`/`created_at`/`wall_clock`,
  `session_id`/`world_id`, `task`/`goal_dir`/`goal_dist`), non-opaque
  `take`/`take_uid`/`quality`/`quality_source` tokens, unexpected free text,
  `pilot-` player-alias-looking strings, person-name-looking strings in
  unexpected fields; unexpected benign fields are warnings.
- Manifest: forbidden keys outside the collector's declaration blocks
  (`included.*`, `redactions.*`, `files[]`), embedded path/`player:` text.
- Consent/license text hash is verified during manifest verification
  (`consent_license` check). Non-UTF-8 lines and malformed rows degrade to
  warnings/raw-key checks instead of panicking.

### 4. Ledger, dedup and decisions (`src/ledger.rs`)

State folder (default `%LOCALAPPDATA%\Ferncove Review\`, overridable with
`--state-dir`):

- `review-state.json` — latest-state snapshot written atomically (temp file +
  rename). A missing file means an empty ledger; a corrupt file is an error and
  is never overwritten.
- `decisions.jsonl` — append-only one-JSON-object-per-line decision log.
- `accepted/<bundle_id>/` — optional accepted copy: `bundle/<original files>`
  plus `decision.json`; created with exclusive directory creation, so an
  existing accepted copy is **never overwritten**. On copy, the source bundle is
  untouched and copied files are re-hashed against the scanned digests; a
  failure cleans up the partial folder.
- `cache/` — transient extraction work folders, removed after each scan.

Ledger key: `zip:<zip bytes sha256>` for ZIPs, `folder:<content sha256>` for
folders (digest over all allowlisted files except `manifest.json`, order
independent). A rescan of the same artifact updates the same entry while
preserving its decision, note, tags, group and accepted-copy fields.

Duplicate / leakage checks compare against every *other* ledger entry:

- duplicate ZIP SHA-256, duplicate `bundle_id`, duplicate `take_uid`,
- overlapping shard SHA-256 hashes,
- contributor train/eval conflict: if a contributor already has an entry in
  candidate group `train` (or `eval`), assigning a different group is blocked.
  Same group is allowed and reported; existing groups in use are listed.

Eligibility (`eligibility.accept_eligible`) requires **all** of:

1. bundle verification passed (no errors, hashes valid),
2. independent validation passed (no errors and no summary disagreements),
3. zero critical leak findings,
4. `dedup.clean` (no blocking duplicate/shard/group finding).

Decisions: `pending`, `accepted`, `rejected`, `needs_followup` (CLI aliases:
`accept|accepted`, `reject|rejected`, `followup|needs_followup|needs-followup`).
Non-accept decisions are allowed for ineligible bundles; `accept` is refused
unless eligible, including under the proposed `--group`. Accepted copies are
single-use: a second `--accept-copy` for the same bundle id is refused.

`list` prints the ledger entries or, with `--json`, the full `review-state.json`
document. `list` on a missing state folder exits 0 with an empty ledger.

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

`ScanReport` (schema 1) includes: `app`, `report_schema`, `scanned_at_utc`,
`source_path`, `source_kind`, `entry_key`, `bundle_sha256`, `content_sha256`,
`manifest_first`, `sibling_sha256`, `checks[]`, `verification`, `validation`,
`leaks`, `dedup`, `eligibility` (`accept_eligible`, `blockers`),
`preview_frames[]` (tick, view_tick, palette ids, entity cell count, entity
count), `ledger` (entry key, recorded/new entry, previous decision/note/group)
and `validator_scope`. Preview grids are intentionally not duplicated in JSON;
the GUI receives them from the same scan in memory.

## Module map

| File | Responsibility |
|---|---|
| `src/brand.rs` | Central brand strings, state folder default, view label. |
| `src/util.rs` | SHA-256, UTC time, atomic writes, capped line/string reading, BOM stripping. |
| `src/bundle.rs` | Safe ZIP/folder open, allowlist/caps, manifest + hashes + sibling `.sha256` verification. |
| `src/validate.rs` | Independent schema-2 row validator, view contract, stats, action histogram, preview extraction, report/manifest consistency. |
| `src/leaks.rs` | Text/structure/meta/manifest leak categories. |
| `src/view.rs` | 48x27 `rle2_v1` RLE decode/encode, palettes, preview frames. |
| `src/ledger.rs` | Atomic ledger, append-only decisions, dedup/leakage checks, accept-copy. |
| `src/scan.rs` | End-to-end scan orchestration shared by CLI and GUI. |
| `src/cli.rs` | Strict argument parser, help, text/JSON output, exit codes. |
| `src/gui.rs` | eframe/egui 900x600 desktop app. |
| `src/fixture.rs` | Self-contained synthetic bundle generator for tests/demos. |
| `tests/cli.rs` | End-to-end binary + library tests. |

## Limits and non-goals

- Not a legal certification; automated checks aid a human reviewer. Acceptance
  is a reviewer judgement.
- The validator is an independent subset of the collector/agent rules, not the
  agent validator binary; passing it does not prove data quality.
- The preview is a coarse semantic rendering, not a screenshot.
- No network access, no telemetry, no upload, no account system.
- The reviewer extracts ZIPs only to its own transient cache; it never writes
  to the input bundle.
- Manifest entry order is validated as a warning only, matching the bundle
  contract, so a non-first manifest remains acceptable.
