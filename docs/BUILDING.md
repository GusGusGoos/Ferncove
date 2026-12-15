# Building, testing and packaging notes

## Prerequisites

- Windows 10/11 x64.
- Rust stable with the MSVC toolchain and Visual Studio Build Tools (C++
  linker/Windows SDK).
- For the Recorder staging step only: a Luanti 5.18.1 tree with Mineclonia
  0.124.1 (`-LuantiSource` or `FERNCOVE_LUANTI_SOURCE`) and the dataset
  validator executable (`-ValidatorExe` or `FERNCOVE_VALIDATOR_EXE`; the
  official Recorder release bundles it as `tools\ferncove.exe`).

None of the public apps require a GPU.

## Build commands

Run these inside each app folder:

```powershell
cd apps\recorder; cargo build --release
cd apps\reviewer; cargo build --release
cd apps\player;   cargo build --release
cd apps\relay;    cargo build --release
```

Or build all four with the profile-path remap helper:

```powershell
.\scripts\build-release.ps1
```

## Tests

```powershell
cd apps\recorder; cargo test --release
cd apps\reviewer; cargo test --release --offline
cd apps\relay;    cargo test --release -- --test-threads=1
cd apps\player;   cargo build --release
```

Notes:

- Recorder tests cover path, sanitization, formatting and validation helpers;
  its headless smoke path is `ferncove-recorder.exe smoke --data-dir <fresh>
  --seconds 6`.
- Reviewer tests build self-contained synthetic bundles in memory.
- Relay tests use loopback HTTP only (no GPU, no live Luanti).
- Player is a GUI-adjacent Win32 injector; CI builds it.
- GitHub hosted CI runs the same commands on Windows.
- PowerShell may report exit code 1 for successful cargo runs because cargo
  writes progress to stderr; trust the final `Finished` / `test result: ok` line.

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
`dist/`) and local data/run folders are gitignored.
