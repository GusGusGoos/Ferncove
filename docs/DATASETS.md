# Datasets and external hosting

## Policy: no gameplay datasets in GitHub

**No gameplay datasets are stored in this GitHub repository, and none should be
added to it.** The repository holds the Ferncove tools, Luanti mods, docs, build
and release scripts, tests and small synthetic test fixtures only. Gameplay
recordings, raw takes, exported bundles, accepted copies, split datasets,
training runs, checkpoints, reference weights, release ZIPs and credentials are
not part of the repository.

The repository's ignore rules exclude local data folders such as `datasets/`,
`data/`, `runs/`, `refweights/`, `worlds/`, `release/` and `dist/`; the only
tracked training-run files are tiny synthetic fixtures used by tests. Ignore
rules are a safety net, not permission: never force-add data, and never attach
bundles/takes/datasets to GitHub issues, pull requests or releases.

## Future external hosting

High-quality, reviewed gameplay datasets will be hosted **externally** — for
example on Google Drive — once the training software is public. At that point,
the project will publish the official download location, version, checksums and
usage notes (for example in a new dataset release announcement or `README`).

**There is no official gameplay dataset download link today.** This document
does not invent or guess URLs. Do not trust links, mirrors or archives claiming
to be official Ferncove datasets until the project publishes one. Code releases
and dataset releases are separate: code release ZIPs contain no gameplay data.

What future dataset releases are expected to contain:

- Only bundles/takes that passed Ferncove Review's automated checks **and**
  human review (see [`REVIEWER.md`](REVIEWER.md)), excluding rejected,
  follow-up and pending items.
- A dataset version and `README` describing layout, source/consent basis,
  candidate `train`/`eval` groups where applicable, and any known limitations.
- Checksums (for example a `SHA256SUMS.txt` or per-file manifest) so downloads
  can be verified for integrity.
- No raw session bundles that the Data Grant says the project will not publish,
  and no world saves, chat, logs, display names or other excluded data.

## Integrity and consent expectations

- **Contributor consent is required.** Exported gameplay data is offered under
  the Ferncove Data Grant (see
  `apps/recorder/assets/DATA_GRANT.txt` in the source repository; packaged
  as `DATA-GRANT.txt` in the Recorder package),
  separate from the MIT license for the software. Contributors keep ownership;
  the project will not sell the data or publish raw session bundles; contributors
  can request deletion of an exported bundle by quoting its `bundle_id` from
  `manifest.json` to the project maintainer (models already trained cannot be
  un-trained). Legacy MiniAGI Collector bundles carry the original
  `MiniAGI-Data-Grant-1` text and hashes and are still accepted by Review.
- **Keep data notices attached.** A bundle contains `LICENSE.txt`,
  `PRIVACY.txt`, `THIRD-PARTY.txt` and `README.txt`; the manifest binds the
  consent and license text hashes. Review verifies these hashes and IDs. Do not
  strip notices or relicense gameplay data as MIT.
- **Verify hashes every time.** Each bundle manifest lists SHA-256 and byte sizes
  for its payload files, and the Recorder writes an optional sibling
  `.zip.sha256`. Review verifies both and fails on mismatches. For any future
  external dataset download, check the published checksum before use:

  ```powershell
  Get-FileHash .\downloaded-dataset.zip -Algorithm SHA256
  # Compare with the checksum published alongside the dataset release.
  ```

  If a downloads page or checksum file does not match, stop and re-download
  from the official location. Never edit bundle files or manifests to bypass a
  mismatch.
- **Respect contributor grouping and privacy.** Keep all takes from the same
  contributor in the same split side (`train` or `eval`), never both. Do not
  publish or redistribute datasets or bundles yourself unless the dataset's
  `README` and the Data Grant allow it; prefer pointing people to the official
  host. Do not put personal information or secrets in notes, tags or issues.
- **Review is a filter, not a guarantee.** Automated Review checks catch
  damaged/inconsistent bundles, critical leak patterns and exact duplicates in a
  local ledger. Review's advisory `data_quality` alarms (frequent deaths, long
  idle stretches, repetitive actions, rapid yaw flailing, position jumps,
  frequent dimension changes) are WARN-only heuristics that never block
  acceptance. Gameplay quality and manual issues (AFK/idle, intentional
  deaths/suicide farming, random flailing, macro spam, fast resets, near-copied
  takes) remain human-review checks. Dataset maintainers should keep the review
  ledger/decision records and be prepared to remove bad takes in later versions.

## Preparing and using data after the training software is public

These steps apply when you have an official dataset release (or your own
reviewed and accepted bundles) and are running the public training software
locally. The Ferncove Trainer and Studio are not part of this public repository
yet, so the `ferncove.exe` commands below describe the expected hand-off once
that software is released. All commands below are Windows PowerShell examples;
see [`BUILDING.md`](BUILDING.md) for toolchain requirements of the public apps.

1. **Download only from the official location** published by the project, and
   verify the archive's checksum. Keep the original archive and checksum
   manifest unchanged in a read-only or backup folder.
2. **Extract outside the repository** into a dedicated folder (for example
   `D:\FerncoveData\<version>\`). Do not place datasets, runs or bundles in a
   git working tree.
3. **Inspect what you received.**
   - If it contains bundle ZIPs, scan one locally and read the checklist:
     `.\ferncove-review.exe scan .\some-bundle.zip` (use your own `--state-dir`
     if you want local decisions/dedup against your own bundles).
   - If it contains a take folder (`meta.json` plus numbered `.jsonl` shards),
     when the training software is available check it directly:
     `.\ferncove.exe dataset check --dir <take-folder> --json`.
   - Confirm the dataset `README` layout/version and that hashes match. Never
     run executables or scripts bundled inside a dataset; Ferncove data should
     contain only data and notices.
4. **Prepare flat take folders and disjoint splits.** The trainer reads a flat
   take directory (`meta.json` + shards) and does not read a `.zip` bundle. If a
   downloaded bundle is a ZIP, extract it to a working folder and use its
   `take` folder. Then:

   ```powershell
   .\ferncove.exe dataset check --dir <take-folder> --json
   .\ferncove.exe dataset split --take <take-folder> `
     --train-out <fresh-train-folder> --eval-out <fresh-eval-folder> `
     --holdout-frac 0.1 --json
   ```

   Use fresh output folders; the source take is never modified. Use
   `--holdout-shards N` instead of `--holdout-frac` if the dataset instructions
   specify a shard count. Keep contributor `train`/`eval` assignments disjoint
   across the whole dataset.
5. **Train and evaluate locally.** Point Studio or `ferncove.exe` at the base
   checkpoint and your split folders, for example:

   ```powershell
   .\ferncove.exe game-train --base <base-checkpoint> --out <fresh-run-folder> `
     --take <train-take-folder> --eval-take <eval-take-folder>
   .\ferncove.exe game-eval --base <fresh-run-folder> --take <eval-take-folder> --json
   ```

   Training writes a fresh run folder and never overwrites the base checkpoint.
   The published reference checkpoint is external (about 7.7 GB) and is not in
   the repository or code release ZIPs. Never select a final model on the eval
   frames.
6. **Record provenance locally.** Note the dataset version/checksum, which
   accepted bundle IDs were used for train vs eval, the split command and the
   training configuration. Keep these records with your runs, not in GitHub.

## If there is no dataset yet

There is no official dataset download today. If you are a contributor, export
bundles from Recorder and share them only the way the project maintainer
instructs; do not upload raw takes or bundles to GitHub. If you need to request
deletion of a bundle you contributed, contact the project maintainer with its
`bundle_id`. For review guidance, read [`REVIEWER.md`](REVIEWER.md); for bundle
format/privacy details, read [`DATA.md`](DATA.md).
