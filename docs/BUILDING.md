# Building, testing and packaging notes

## Prerequisites

- Windows 10/11 x64.
- Rust stable with the MSVC toolchain and Visual Studio Build Tools (C++
  linker/Windows SDK). There is no Node.js or Python build step.
- For the Recorder staging step only: a Luanti 5.18.1 tree with Mineclonia
  0.124.1 (`-LuantiSource` or `FERNCOVE_LUANTI_SOURCE`) and the dataset
  validator executable (`-ValidatorExe` or `FERNCOVE_VALIDATOR_EXE`; the
  official Recorder release bundles it as `tools\ferncove.exe`). The public
  repository does not contain Trainer, so pass the validator explicitly rather
  than relying on a local fallback.

None of the public apps require a GPU, ROCm or an NVIDIA/CUDA toolkit.

## Build commands

Run these inside each app folder:

```powershell
Push-Location apps\recorder; cargo build --release; Pop-Location
Push-Location apps\reviewer; cargo build --release; Pop-Location
Push-Location apps\player;   cargo build --release; Pop-Location
Push-Location apps\relay;    cargo build --release; Pop-Location
```

Or build all four with the profile/checkout-path remap helper:

```powershell
.\scripts\build-release.ps1
.\scripts\build-release.ps1 -Apps reviewer,relay
```

Outputs are under each app's `target\release\`:

- Recorder: `ferncove-recorder.exe`
- Review: `ferncove-review.exe`
- Player: `ferncove-player.exe`
- Relay: `ferncove-relay.exe`

## Tests

From the repository root:

```powershell
Push-Location apps\recorder; cargo test --release; Pop-Location
Push-Location apps\reviewer; cargo test --release; Pop-Location
Push-Location apps\relay;    cargo test --release -- --test-threads=1; Pop-Location
Push-Location apps\player;   cargo build --release; Pop-Location

# Repository hygiene and PowerShell syntax checks (same as CI)
.\scripts\check-repo-hygiene.ps1
```

Notes:

- Recorder tests cover path, sanitization, formatting, staging and validation
  helpers; its headless smoke path is `ferncove-recorder.exe smoke --data-dir
  <fresh> --seconds 6`.
- Reviewer tests build self-contained synthetic bundles in memory, plus a small
  static synthetic Recorder-export golden fixture under
  `apps\reviewer\tests\fixtures\recorder-export\` shared with the dataset
  contract. These are not gameplay data.
- Relay tests use loopback HTTP only (no GPU, no live Luanti). Relay validator
  tests read the synthetic observation fixtures under
  `apps\relay\tests\fixtures\player-bridge-test\`.
- Player is a Win32 action injector; CI builds it.
- PowerShell may report exit code 1 for successful cargo runs because cargo
  writes progress to stderr; trust the final `Finished` / `test result: ok` line.
- GitHub hosted CI runs the hygiene job and the four app checks on Windows.

## Recorder staging

`apps\recorder\scripts\stage.ps1 -Zip -LuantiSource <luanti> -ValidatorExe
<validator.exe>` builds the portable Recorder directory and ZIP. It copies only
the needed Luanti subset, the four legacy-ID Ferncove mods (`miniagi_agent`,
`miniagi_bridge`, `miniagi_recorder`, `miniagi_collector`), notices and
licenses, then writes `VERSION.json` with hashes. The relay observer mod is
never included in the Recorder package.

The staged bundle is verified on every start with `ferncove-recorder.exe
verify`; this re-hashes bundled files against `VERSION.json` as a consistency
check, not a cryptographic signature.

## No hidden data or reference weights

The repository contains no datasets, recordings, worlds, reference checkpoints
or release archives. Build output (`target/`), packaging output (`release/`,
`dist/`) and local data/run folders are gitignored. Never commit gameplay
takes, bundles or `.jsonl` data; the only tracked `.jsonl` files are the tiny
synthetic Reviewer golden fixture explicitly allowlisted by the hygiene script.

See [`RELEASING.md`](RELEASING.md) for packaging and checksums, and
[`DATASETS.md`](DATASETS.md) for the external dataset hosting policy.
