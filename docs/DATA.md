# Data, bundles and review

## Raw takes vs bundles

The Recorder stores raw sessions locally under
`%LOCALAPPDATA%\Ferncove\Recorder\worlds\<world-id>\recordings\<player>\<take>\`.
A take directory contains `meta.json` and numbered shards `000001.jsonl`,
`000002.jsonl`, … plus local validation information. Raw takes are never
modified by Review and stay on the contributor's machine until they choose to
export.

An exported bundle is an allowlist-built ZIP. New Ferncove Recorder exports use
`"format": "ferncove-bundle"`, `"bundle_version": 1` and
`"license": {"id": "Ferncove-Data-Grant-1"}`. Bundles exported by the earlier
MiniAGI Collector (`"miniagi-collector-bundle"` / `"MiniAGI-Data-Grant-1"`) are
still accepted by Ferncove Review with their original text and hashes.

Layout of a bundle:

```text
manifest.json          first ZIP entry; hashes every payload file
take/meta.json         sanitized take metadata
take/NNNNNN.jsonl      sanitized gameplay rows
validation/report.json sanitized quality summary (bytes match exported shards)
README.txt
LICENSE.txt            Ferncove Data Grant (or legacy MiniAGI Data Grant)
PRIVACY.txt
THIRD-PARTY.txt
```

The ZIP's sibling `.zip.sha256` file is written at export time and checked by
Review when present.

## Redactions and privacy

Export sanitizes each row before hashing and compression:

- Removes row fields `name`, `t`, `note`, `quality`, `task`, `goal_dir`,
  `goal_dist`.
- Removes meta fields `player`, `note`, `notes`, `session_id`, `world_id`,
  `started`, `ended`.
- Removes entity `guid` and itemstrings containing `player:`; rewrites
  `player:<name>` entity names to `player`.
- Drops the world save, logs, chat, free-text notes and display name.
- Coarsens timestamps in the manifest to the hour.

Bundles only contain gameplay rows plus the sanitized metadata, validator
summary and notices. No account, email, IP address, computer username or
network upload is involved. The Recorder's V1 has no upload code.

## Review flow

`ferncove-review.exe` (or `ferncove-review.exe scan <bundle.zip|dir> --json`)
performs:

1. **Safe open / manifest verification** — ZIP extraction only to a transient
   cache, strict path/entry/size caps, allowlisted payload names, manifest
   format/version/identity/hashes, required notices, consent and license hashes,
   privacy declarations.
2. **Independent validation** — row schema/order, action ranges and agreement
   with controls/deltas, inventory sanity, `rle2_v1` view and vox16 RLE checks,
   recomputed statistics compared against `validation/report.json` and manifest
   summaries. Any disagreement fails `passed`.
3. **Leak scan** — manifest/meta/shards scanned for Windows paths, user
   profiles, `player:` refs, forbidden keys and display-name heuristics;
   findings store descriptions, never raw secrets.
4. **Dedup** — ZIP SHA-256, `bundle_id`, `take_uid`, shard hashes and
   contributor train/eval group conflicts in a local ledger.
5. **Preview and decision** — 48×27 coarse semantic block preview (labelled
   *not a screenshot*), action bars and stats. Accept requires valid
   verification, passing validation, zero critical leaks and no
   duplicate/leakage conflict.

State defaults to `%LOCALAPPDATA%\Ferncove\Review\`: `review-state.json`
(atomic ledger), `decisions.jsonl` (append-only), `accepted/<bundle_id>/bundle/`
(single-use accept copy) and a transient scan cache.

Review is a decision aid, not a legal certification. Leak heuristics can miss
novel encodings or false-positive on name-like strings.

## Take validation

Recorder runs the bundled dataset validator (`dataset check --dir <take> --json
--min-minutes 0`) before offering export. Review independently re-validates the
exported bundle according to the rules in "Review flow" above.

## Data Grant vs MIT

The MIT license covers Ferncove software, mods, documentation and assets.
Contributed gameplay data that a contributor chooses to export is offered under
the separate Ferncove Data Grant
(`apps/recorder/assets/DATA_GRANT.txt`), not under MIT.
