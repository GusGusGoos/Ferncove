# Releasing

Everything here is local by default. `scripts/release.ps1` writes archives into
`release/` (gitignored) and never pushes to a remote or uploads data.

## Local release build

From the repository root, build the release executables with the local profile
path remapped out of debug metadata:

```powershell
.\scripts\build-release.ps1
```

Package the apps:

```powershell
# Review, Player and Relay only
.\scripts\release.ps1 -Release 0.1.0 -SkipRecorder

# All four public apps; Recorder staging needs Luanti/Mineclonia and the validator
.\scripts\release.ps1 -Release 0.1.0 `
  -LuantiSource C:\path\to\luanti `
  -ValidatorExe C:\path\to\validator.exe
```

`-Force` replaces existing archives in `release\`. Use a fresh `-OutDir` to
write somewhere else.

## Outputs

Written to `release\` (or `-OutDir`):

- `Ferncove-Review-<ver>-windows-x64.zip` — `ferncove-review.exe`, README,
  license/notices and data/building docs.
- `Ferncove-Player-<ver>-windows-x64.zip` — `ferncove-player.exe`, README and
  client helper scripts.
- `Ferncove-Relay-<ver>-windows-x64.zip` — `ferncove-relay.exe`, README,
  `REMOTE.md`, observer mod, server-pack example/scripts and staged server pack.
- `Ferncove-Recorder-<ver>.zip` — portable Luanti 5.18.1 + Mineclonia 0.124.1,
  the four legacy-ID mods, Recorder executable, validator tool, licenses and
  `VERSION.json`; also a sibling `.zip.sha256` sidecar.
- `SHA256SUMS.txt` — lowercase SHA-256 lines for every archive in the run.

`-SkipRecorder` skips the Recorder package when only the non-GPU apps are being
packaged.

## Checks

Before uploading a release:

1. Verify each archive hash against `SHA256SUMS.txt` and the Recorder sidecar.
2. Scan archives for build output, local user-profile paths, logs, PDBs,
   datasets or secrets.
3. Confirm the Recorder archive contains the four legacy mods and does **not**
   contain `ferncove_observer`.
4. Optionally run the Recorder headless smoke (`ferncove-recorder.exe smoke
   --data-dir <fresh> --seconds 6`) and scan the exported bundle with
   `ferncove-review.exe scan <bundle> --json`.

## GitHub workflows

- `.github/workflows/ci.yml` runs on Windows: tests for Recorder, Review and
  Relay, and a release build of Player.
- `.github/workflows/release.yml` is manual (`workflow_dispatch`): it builds
  Review, Player and Relay, packages them with `-SkipRecorder`, uploads them as
  a workflow artifact and creates a draft GitHub Release. Attach the locally
  built Recorder archive (and update `SHA256SUMS.txt`) before publishing.
