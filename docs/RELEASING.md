# Releasing locally

Release executables are built and checksummed locally. Nothing in the build or
release scripts pushes to a remote or uploads data. Release packages contain
code, documentation, configs, mods and pinned third-party game files only; they
never include gameplay datasets, takes, bundles, checkpoints, reference weights,
credentials or local worktrees. Gameplay datasets are not stored in GitHub and
will be hosted externally later (for example Google Drive) once the training
software is public - never attach datasets or bundles to a GitHub Release. See
[`DATASETS.md`](DATASETS.md).

The repository is initialized with git history on `main` and a configured
`origin` remote; publishing is a manual maintainer action (see section 4).
Release version for the current public package set is `0.1.0`; all four public
apps are Cargo packages at that version. Ferncove Trainer and Studio are not
part of this public repository.

## 1. Build the four apps

Recommended release build (sets `--remap-path-prefix` for the local user profile
and checkout/toolchain paths so the Windows account name and local paths are not
embedded in binaries):

```powershell
.\scripts\build-release.ps1
```

`build-release.ps1` runs `cargo build --release` inside each selected app and
accepts `-Apps reviewer,relay` to build a subset. It rejects a pre-set
`CARGO_ENCODED_RUSTFLAGS`; pass `-RemapFrom` / `-RemapTo` if you need custom
prefixes. See [`BUILDING.md`](BUILDING.md) for prerequisites. The release
script expects these built binaries:

- `apps/recorder/target/release/ferncove-recorder.exe`
- `apps/reviewer/target/release/ferncove-review.exe`
- `apps/player/target/release/ferncove-player.exe`
- `apps/relay/target/release/ferncove-relay.exe`

None of the public apps require a GPU or ROCm.

## 2. Run tests and hygiene checks

From the repository root:

```powershell
Push-Location apps\recorder; cargo test --release; Pop-Location
Push-Location apps\reviewer; cargo test --release; Pop-Location
Push-Location apps\relay;    cargo test --release -- --test-threads=1; Pop-Location
Push-Location apps\player;   cargo build --release; Pop-Location

# Repository hygiene and PowerShell syntax checks (same as CI)
.\scripts\check-repo-hygiene.ps1
```

Reviewer tests can also run with `--offline` when dependencies are cached.
Relay tests need only loopback HTTP. Player is built by CI. See
[`BUILDING.md`](BUILDING.md) for test notes and PowerShell exit-code quirks.

## 3. Stage and package

From the repository root:

```powershell
# Recorder staging needs a Luanti 5.18.1 + Mineclonia 0.124.1 source tree and
# the dataset validator executable (public repo has no Trainer fallback):
.\scripts\release.ps1 -Release 0.1.0 -LuantiSource C:\path\to\luanti `
  -ValidatorExe C:\path\to\validator.exe

# Or set FERNCOVE_LUANTI_SOURCE and FERNCOVE_VALIDATOR_EXE and omit the flags.

# Non-GPU packages without the Recorder (no Luanti source needed):
.\scripts\release.ps1 -Release 0.1.0 -SkipRecorder

# Other optional flags:
# -OutDir C:\temp\out      write packages somewhere other than release\
# -ValidatorExe <exe>      dataset validator copied to tools\ferncove.exe
# -Force                   replace existing ZIPs and SHA256SUMS.txt
```

The `-Release` value must start with a letter or digit and contain only
letters, digits, dots, dashes or underscores. The script validates inputs,
refuses excluded directories/files (such as `.git`, `target`, `dist`, `runs`,
`datasets`, `data`, `refweights`, `worlds`, `release`, tokens, keys and logs),
scans staged text/binary files for embedded local user-profile paths, writes
through a temporary staging folder and cleans it up. Recorder staging also
accepts `-ValidatorExe` (or `FERNCOVE_VALIDATOR_EXE`); a public checkout must
pass the validator explicitly (the official Recorder package bundles it as
`tools\ferncove.exe`). The Luanti/Mineclonia tree must be supplied by the
maintainer, and `stage.ps1` records pinned version labels without verifying the
source tree's versions.

The script writes into `release/` by default (ignored by git):

- `Ferncove-Recorder-0.1.0.zip` (+ `.zip.sha256`) - portable Recorder staged by
  `apps/recorder/scripts/stage.ps1`: pinned Luanti 5.18.1 and Mineclonia 0.124.1,
  the four legacy `miniagi_*` mods, `tools\ferncove.exe` validator, `licenses\`
  notices, `VERSION.json`, `DATA-GRANT.txt`, `PRIVACY.txt`, `README.txt` and
  third-party notices.
- `Ferncove-Review-0.1.0-windows-x64.zip` - `ferncove-review.exe`, `LICENSE`,
  `THIRD-PARTY-NOTICES.md`, the reviewer README, and documentation:
  `ARCHITECTURE.md`, `DATA.md`, `BUILDING.md`, `DATASETS.md`,
  **`REVIEWER.md`** (the reviewer guide), `REMOTE.md` and `RELEASING.md`
  (flat in the package root with sibling links preserved), so reviewers get
  the full guide inside the Review package.
- `Ferncove-Player-0.1.0-windows-x64.zip` - `ferncove-player.exe`, `LICENSE`,
  `THIRD-PARTY-NOTICES.md`, Player README and `scripts\`.
- `Ferncove-Relay-0.1.0-windows-x64.zip` - `ferncove-relay.exe`, `LICENSE`,
  `THIRD-PARTY-NOTICES.md`, Relay README, docs (`REMOTE.md`,
  `ARCHITECTURE.md`, `DATA.md`, `DATASETS.md`, `REVIEWER.md`, `BUILDING.md`,
  `RELEASING.md`), `server-pack.example\`, mods, scripts and the staged server
  pack (`VERSION.json`, `SHA256SUMS.txt` and the three server mods).
- `SHA256SUMS.txt` - lowercase SHA-256 sums for the ZIP archives generated by
  that `-Release` run, sorted by file name. ZIPs for other release versions
  left in the same folder are not included in the new sums file.

Existing output ZIPs, the Recorder `.zip.sha256` sidecar and `SHA256SUMS.txt`
are never overwritten without `-Force`. `release/` is local working output and
is ignored by git; do not commit it or attach datasets/bundles to it.

## 4. Publish to GitHub manually

The repository already has `main`, a commit and an `origin` remote configured.
The maintainer is responsible for the push destination and credentials; no
script here contacts a remote or uploads anything.

1. Check `git status` and `git diff` so only intended source/docs/script changes
   are included (no `target/`, `dist/`, `release/`, `runs/`, datasets, bundles,
   takes, reference weights, credentials or local paths).
2. Run `.\scripts\check-repo-hygiene.ps1` and the tests above.
3. Commit and push manually to the configured remote (`git push origin main`,
   and push a tag such as `v0.1.0` if you use tags).
4. Attach the files in `release/` to a GitHub Release for that tag (for example
   `v0.1.0`). Verify no datasets, bundles, tokens, logs or local-account paths
   are present, and do not add gameplay data to release assets - future
   datasets are hosted separately/externally (see [`DATASETS.md`](DATASETS.md)).

For a fresh copy or fork: initialize with `git init`, add your own remote,
verify `git status` and `git ls-files` show no build outputs, runs, data,
bundles or secrets, then commit and push manually. Test fixtures belong only in
the synthetic reviewer golden fixture and relay observation fixture folders
called out in `scripts/check-repo-hygiene.ps1`.

## 5. CI and release workflow

- `.github/workflows/ci.yml` runs on `windows-latest` for pushes to `main` and
  pull requests: a hygiene job runs `scripts/check-repo-hygiene.ps1` (repository
  hygiene and PowerShell syntax), then the app matrix runs:
  - Recorder: `cargo test --release`
  - Review: `cargo test --release`
  - Relay: `cargo test --release -- --test-threads=1` (loopback HTTP only)
  - Player: `cargo build --release` (run any tests present locally with
    `cargo test --release`)
- `.github/workflows/release.yml` is a manual `workflow_dispatch` with a
  `version` input (default `0.1.0`). It validates the version, runs the hygiene
  script, builds Review, Player and Relay with remapped paths, runs
  `scripts\release.ps1 -Release <v> -SkipRecorder`, uploads artifact
  `ferncove-non-gpu-<v>` containing `release/*.zip` and
  `release/SHA256SUMS.txt`, and creates a **draft** GitHub Release tag
  `v<version>` with reminder notes. The official Recorder package is produced
  locally by `scripts\release.ps1` because it bundles pinned Luanti/Mineclonia
  and a dataset validator; attach it to the draft release, update
  `SHA256SUMS.txt`, and publish manually.

No dataset download links are produced by the release scripts. Dataset hosting
is separate and external (see [`DATASETS.md`](DATASETS.md)).
