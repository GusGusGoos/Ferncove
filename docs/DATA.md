# Data, bundles and review

This document describes how Ferncove stores recordings, builds privacy-safe
bundles, reviews them and hands accepted takes to the trainer. For the
step-by-step human review guide (including manual red flags such as AFK,
intentional deaths, macros and reused takes), see [`REVIEWER.md`](REVIEWER.md).
For dataset hosting, checksums and consent expectations, see
[`DATASETS.md`](DATASETS.md).

## Raw takes vs bundles

The Recorder stores raw sessions locally under
`%LOCALAPPDATA%\Ferncove\Recorder\worlds\<world-id>\recordings\<player>\<take>\`.
A take directory contains `meta.json`, numbered shards `000001.jsonl`,
`000002.jsonl`, ... plus local validation information. Raw takes are never
modified by Review and stay on the contributor's machine until they choose to
export or share them.

An exported bundle is an allowlist-built ZIP. New Ferncove Recorder exports use
`"format": "ferncove-bundle"`, `"bundle_version": 1` and
`"license": {"id": "Ferncove-Data-Grant-1"}`. The export defaults to
`Documents\Ferncove Contributions\` and writes a sibling `.zip.sha256` file next
to the ZIP. Bundles exported by the earlier MiniAGI Collector
(`"miniagi-collector-bundle"` / `"MiniAGI-Data-Grant-1"`) are still accepted by
Ferncove Review with their original text and hashes.

Layout of a bundle:

```text
manifest.json          manifest entry; Recorder writes it first; hashes every payload file
take/meta.json         sanitized take metadata
take/NNNNNN.jsonl      sanitized gameplay rows
validation/report.json sanitized quality summary (bytes match exported shards)
README.txt
LICENSE.txt            Ferncove Data Grant (or legacy MiniAGI Data Grant)
PRIVACY.txt
THIRD-PARTY.txt
```

The Recorder always writes `manifest.json` first; Review treats a non-first
manifest as a warning for compatibility and also accepts an extracted bundle
folder. Review opens ZIPs read-only into a transient cache with strict caps:
at most 2000 entries, 16 GiB total uncompressed, 4 GiB per file, 1 MiB per
JSONL line, 16 MiB manifest, 4 MiB meta and 16 MiB validation report. The
sibling `.zip.sha256` file is checked by Review when present (folder input has
no sibling check).

## Redactions and privacy

Export sanitizes each row before hashing and compression:

- Removes row fields `name`, `t`, `note`, `quality`, `task`, `goal_dir`,
  `goal_dist`.
- Removes meta fields `player`, `note`, `notes`, `session_id`, `world_id`,
  `started`, `ended`.
- Removes entity `guid` and itemstrings containing `player:`; rewrites
  `player:<name>` entity names to `player`.
- Drops the world save, logs, chat, free-text notes and display name.
- Coarsens timestamps in the manifest to the hour (`"time_precision": "hour"`).

Bundles contain only gameplay rows plus sanitized metadata, validator summary
and notices. The gameplay rows are about 20 rows per second of movement, camera,
controls, health, hunger, breath, experience, hotbar, inventory, item wear and
aim target, plus a 48×27 semantic depth view and a 16×16×16 block sample at
5 per second. The semantic view is **not a screenshot or video**: it contains
block/entity categories and distances, not textures or colours, but it does
describe layout around the player (including buildings).

No account, email, IP address, computer username or network upload is involved.
The Recorder's 0.1.0 has no upload code; bundles are shared manually only if
the contributor chooses. Before creating an export, Recorder requires the
contributor to tick the Data Grant consent box (unticked by default). In the
source repository see `apps/recorder/assets/DATA_GRANT.txt` and
`apps/recorder/assets/PRIVACY.txt` (packaged as `DATA-GRANT.txt` and
`PRIVACY.txt` in the Recorder package and as `LICENSE.txt`/`PRIVACY.txt` in
bundle exports).

## External dataset hosting policy

**No gameplay datasets are stored in this GitHub repository.** The repository
contains code, mods, docs, scripts, workflows, synthetic test fixtures and the
tokenizer vocabulary only — no raw takes, exported bundles, accepted copies,
split datasets, training runs, checkpoints, reference weights, release archives
or credentials.

Future high-quality gameplay datasets will be hosted **externally** (for
example on Google Drive) once the training software is public. No official
dataset download link exists today, and this document does not invent one.
Only links officially announced by the project should be used. Dataset releases
are separate from code releases and should never be attached to GitHub issues,
pull requests or releases. See [`DATASETS.md`](DATASETS.md) for integrity,
consent and data-preparation guidance.

## Review flow

`ferncove-review.exe` (GUI) and its `scan` / `decision` / `list` CLI commands
perform a local-only review. The full human workflow is in
[`REVIEWER.md`](REVIEWER.md); the automated pipeline is:

1. **Safe open / manifest verification** — ZIP extraction only to a transient
   cache, strict path/entry/size caps, allowlisted payload names, manifest
   format/version/identity/file hashes, required documents, consent and license
   hashes, privacy declarations, and the optional sibling `.sha256`.
2. **Independent validation** - schema-2 take metadata and row checks: JSON
   shape, contiguous shard numbering, monotonic ticks/gaps, position/health
   sanity, action ranges and agreement with controls/look deltas (with `aux1`
   and `sprint` equivalent for the sprint bit), hotbar slot alignment,
   inventory sanity, `rle2_v1` view contract and vox16 RLE checks.
   Recomputed statistics are compared against `validation/report.json` and
   manifest summaries; any disagreement fails `passed`. This is an independent
   re-implementation of dataset-check rules, not the Recorder validator binary.
   Advisory `quality_signals` heuristics are computed in the same pass but never
   change `passed`.
3. **Leak scan** - `manifest.json`, `take/meta.json`, the four notices,
   `validation/report.json` and the shards are scanned for Windows
   absolute/user/AppData paths, `player:` references, forbidden row and
   metadata keys, wall-clock/session/world fields and display-name heuristics;
   findings store descriptions, never raw secrets. Critical findings block
   Accept; warnings do not.
4. **Dedup** - ZIP SHA-256, `bundle_id`, `take_uid`, shard hashes and
   contributor train/eval group conflicts are checked against non-rejected
   entries in the local `review-state.json` ledger (rejected entries stay in
   history but do not block corrected re-exports). Matching is exact and
   local-only (no fuzzy or row-level duplicate detection).
5. **Advisory quality signals** - `validation.quality_signals` and the
   `data_quality` checklist row (PASS/WARN; never FAIL) compute heuristics for
   frequent deaths, long idle stretches, repetitive actions, rapid yaw
   flailing, position jumps and frequent dimension changes. They never block
   Accept or certify quality; see [`REVIEWER.md`](REVIEWER.md) for thresholds
   and limitations.
6. **Preview and decision** - coarse 48×27 semantic block preview (first up to
   8 decoded eye frames, labelled *not a screenshot*), action distribution bars
   and basic statistics. Accept requires valid verification, passing
   validation, zero critical leaks and no duplicate/leakage conflict. Accept
   is **not** automated quality certification: AFK/idle play, suicide farming
   or repeated intentional deaths, random flailing, macros/automated spam, fast
   resets, near-copied/reused takes and other manual concerns must be checked
   by the human reviewer (see [`REVIEWER.md`](REVIEWER.md)).

State defaults to `%LOCALAPPDATA%\Ferncove\Review\`: `review-state.json`
(atomic ledger), `decisions.jsonl` (append-only decision history),
`accepted/<bundle_id>/` (optional single-use accept copy) and a transient scan
cache. Review has no network code, never modifies or deletes the source bundle,
and stores notes/tags only in the local ledger. An accepted copy contains:

- **ZIP input:** the original ZIP preserved as
  `accepted/<bundle_id>/bundle/<original-name>.zip` (plus its sibling
  `.sha256` when present), re-hashed while copying and never overwritten.
- **Folder input:** the allowlisted bundle files copied under
  `accepted/<bundle_id>/bundle/` (including `take/`), re-hashed and never
  overwritten.

Each accepted copy also has `accepted/<bundle_id>/decision.json` recording the
decision and hashes. Review is a decision aid, not a legal certification. Leak
heuristics can miss novel encodings or false-positive on name-like strings, and
exact dedup cannot detect edited copies.

## From Review to future training

The Ferncove Trainer and Studio are not part of this public repository yet.
When the training software is available it expects a **flat take directory**
containing `meta.json` and numbered `.jsonl` shards directly inside; it does
**not** ingest `.zip` bundles or a bundle root directory. Prepare accepted
bundles now so they are ready for that hand-off:

- If you reviewed a ZIP, extract its accepted copy
  (`...\accepted\<bundle_id>\bundle\<original-name>.zip`) into a working folder
  and use the folder that directly contains `meta.json` and the shards.
- If you reviewed an extracted folder, use
  `...\accepted\<bundle_id>\bundle\take\` directly.

Keep accepted copies, extracted takes, future splits, runs and model packs
outside the code repository. The expected future validation and split commands
look like this:

```powershell
# Validate a take directory
.\ferncove.exe dataset check --dir <take-dir> --json

# Create disjoint train/eval splits (source take is never modified)
.\ferncove.exe dataset split --take <take-dir> `
  --train-out <fresh-train-dir> --eval-out <fresh-eval-dir> `
  --holdout-frac 0.1 --json
```

`dataset split` requires fresh, different output folders and writes disjoint
splits; `--holdout-shards N` can be used instead of `--holdout-frac F` (default
holds out roughly 10% from the tail, at least one shard). Keep all takes from
the same contributor in the same split side (`train` or `eval`) - never both -
and never select a final model on the held-out/test frames. The training
software's own documentation will cover the full split and training workflow
when it is released. See [`DATASETS.md`](DATASETS.md) for dataset hosting and
preparation guidance.

## Data Grant vs MIT

The MIT license (the root `LICENSE` file) covers Ferncove software, mods,
documentation and assets. Contributed gameplay data that a contributor chooses
to export is offered under the separate Ferncove Data Grant (`DATA_GRANT.txt`
in the Recorder package; `apps/recorder/assets/DATA_GRANT.txt` in the source
repository), not under MIT. Contributors keep ownership; the project will not sell the data
or publish raw session bundles; deletion requests can be sent to the project
maintainer quoting the `bundle_id` (models trained before a deletion cannot be
un-trained). Legacy MiniAGI Collector bundles keep their original Data Grant
text and hashes and are accepted by Review read-only. The grant and privacy
notice are plain-language documents, not legal advice, and are meant to be
reviewed by the project owner before public contributions.
