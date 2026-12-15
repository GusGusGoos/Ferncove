# Stage a self-contained Ferncove Recorder bundle directory (and optionally a ZIP).
#
#   powershell -ExecutionPolicy Bypass -File .\scripts\stage.ps1
#   powershell -ExecutionPolicy Bypass -File .\scripts\stage.ps1 -Zip
#   powershell -ExecutionPolicy Bypass -File .\scripts\stage.ps1 -OutDir C:\temp\recorder-stage
#
# The bundle layout:
#   Ferncove-Recorder-<release>\
#     ferncove-recorder.exe
#     VERSION.json
#     README.txt, LICENSE.txt, DATA-GRANT.txt, PRIVACY.txt, THIRD-PARTY.txt
#     licenses\luanti-LICENSE.txt, mineclonia-*.txt, THIRD-PARTY.txt
#     luanti\bin\luanti.exe, builtin\, client\, clientmods\, fonts\, games\mineclonia\, locale\, mods\miniagi_*\, textures\
#     tools\ferncove.exe
#
# Nothing is written outside -OutDir (default: ..\dist). Existing bundle files
# are refreshed in place; the output folder is never an input.
param(
    [string]$OutDir = "",
    [string]$Release = "0.1.0",
    [string]$LuantiSource = "",
    [string]$ValidatorExe = "",
    [switch]$Zip,
    [switch]$SkipExe
)

$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$recorder = (Resolve-Path (Join-Path $here '..')).Path

if (-not $OutDir) { $OutDir = Join-Path $recorder 'dist' }
if ([string]::IsNullOrWhiteSpace($LuantiSource)) {
    if (-not [string]::IsNullOrWhiteSpace($env:FERNCOVE_LUANTI_SOURCE)) {
        $LuantiSource = $env:FERNCOVE_LUANTI_SOURCE
    } elseif (-not [string]::IsNullOrWhiteSpace($env:MINIAGI_LUANTI_SOURCE)) {
        # Legacy environment variable used before the Ferncove rename.
        $LuantiSource = $env:MINIAGI_LUANTI_SOURCE
    }
}
if ([string]::IsNullOrWhiteSpace($LuantiSource)) {
    throw "Luanti source tree not specified: pass -LuantiSource <dir> or set FERNCOVE_LUANTI_SOURCE (or legacy MINIAGI_LUANTI_SOURCE) to a Luanti 5.18.1 tree with Mineclonia 0.124.1 installed"
}
if (-not $ValidatorExe -and -not [string]::IsNullOrWhiteSpace($env:FERNCOVE_VALIDATOR_EXE)) {
    $ValidatorExe = $env:FERNCOVE_VALIDATOR_EXE
}
if (-not $ValidatorExe) {
    throw "Validator executable not specified: pass -ValidatorExe <path> or set FERNCOVE_VALIDATOR_EXE (the dataset validator bundled as tools\ferncove.exe in official Recorder releases)"
}
$recorderExe = Join-Path $recorder 'target\release\ferncove-recorder.exe'
$modsSrc = Join-Path $recorder 'mods'
$assets = Join-Path $recorder 'assets'
$licenses = Join-Path $recorder 'licenses'

foreach ($p in @($LuantiSource, $ValidatorExe, $modsSrc, $assets, $licenses)) {
    if (-not (Test-Path -LiteralPath $p)) { throw "missing input: $p" }
}
if (-not $SkipExe -and -not (Test-Path -LiteralPath $recorderExe)) {
    throw "recorder binary missing at $recorderExe; run cargo build --release first"
}

$name = "Ferncove-Recorder-$Release"
$stage = Join-Path $OutDir $name
if (Test-Path -LiteralPath $stage) {
    Remove-Item -LiteralPath $stage -Recurse -Force
}
New-Item -ItemType Directory -Force -Path $stage | Out-Null

function Copy-Tree([string]$src, [string]$dst) {
    New-Item -ItemType Directory -Force -Path $dst | Out-Null
    $srcRoot = (Resolve-Path -LiteralPath $src).Path
    Get-ChildItem -LiteralPath $srcRoot -Recurse -Force | ForEach-Object {
        $rel = $_.FullName.Substring($srcRoot.Length + 1)
        $target = Join-Path $dst $rel
        if ($_.PSIsContainer) {
            New-Item -ItemType Directory -Force -Path $target | Out-Null
        } else {
            $parent = Split-Path -Parent $target
            if (-not (Test-Path -LiteralPath $parent)) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
            Copy-Item -LiteralPath $_.FullName -Destination $target -Force
        }
    }
}

function Get-FileSha256([string]$path) {
    return (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
}

# Matches src/paths.rs tree_hash: sorted rel path (forward slashes) + NUL + file bytes.
function Get-TreeSha256([string]$dir) {
    $root = (Resolve-Path -LiteralPath $dir).Path
    $map = New-Object 'System.Collections.Generic.Dictionary[string,string]' ([System.StringComparer]::Ordinal)
    Get-ChildItem -LiteralPath $root -Recurse -File -Force | ForEach-Object {
        $rel = $_.FullName.Substring($root.Length + 1).Replace('\', '/')
        $map[$rel] = $_.FullName
    }
    $rels = New-Object 'string[]' $map.Count
    $map.Keys.CopyTo($rels, 0)
    [Array]::Sort($rels, [System.StringComparer]::Ordinal)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $ms = New-Object System.IO.MemoryStream
    try {
        foreach ($rel in $rels) {
            $rb = [System.Text.Encoding]::UTF8.GetBytes($rel)
            $ms.Write($rb, 0, $rb.Length)
            $ms.WriteByte(0)
            $bytes = [System.IO.File]::ReadAllBytes($map[$rel])
            $ms.Write($bytes, 0, $bytes.Length)
        }
        $hash = $sha.ComputeHash($ms.ToArray())
        return ([BitConverter]::ToString($hash) -replace '-', '').ToLowerInvariant()
    } finally {
        $ms.Dispose()
        $sha.Dispose()
    }
}

Write-Host "[stage] copying portable Luanti (clean subset)"
$luantiDst = Join-Path $stage 'luanti'
$sourceMods = Join-Path $LuantiSource 'mods'
if (-not (Test-Path -LiteralPath $sourceMods)) { throw "Luanti folder missing: $sourceMods" }
foreach ($d in 'bin','builtin','client','clientmods','fonts','games','locale','textures') {
    $src = Join-Path $LuantiSource $d
    if (-not (Test-Path -LiteralPath $src)) { throw "Luanti folder missing: $src" }
    Copy-Tree $src (Join-Path $luantiDst $d)
}
# Keep only Mineclonia (drop the bundled minetest_game to save ~13 MB and avoid ambiguity).
$mtg = Join-Path $luantiDst 'games\minetest_game'
if (Test-Path -LiteralPath $mtg) { Remove-Item -LiteralPath $mtg -Recurse -Force }

# Do not copy the source mods directory wholesale: an unrelated or observer mod
# installed in the Luanti tree must never leak into the Recorder bundle.
$pinnedMods = @('miniagi_agent','miniagi_bridge','miniagi_recorder','miniagi_collector')
Write-Host "[stage] copying pinned mods"
$modsDst = Join-Path $luantiDst 'mods'
New-Item -ItemType Directory -Force -Path $modsDst | Out-Null
$modsHere = Join-Path $sourceMods 'mods_here.txt'
if (Test-Path -LiteralPath $modsHere) {
    Copy-Item -LiteralPath $modsHere -Destination (Join-Path $modsDst 'mods_here.txt') -Force
}
foreach ($m in $pinnedMods) {
    $src = Join-Path $modsSrc $m
    if (-not (Test-Path -LiteralPath $src)) { throw "mod missing: $src" }
    Copy-Tree $src (Join-Path $modsDst $m)
}
$unexpected = @(Get-ChildItem -LiteralPath $modsDst -Force | Where-Object {
    if ($_.PSIsContainer) {
        $pinnedMods -notcontains $_.Name
    } else {
        $_.Name -ne 'mods_here.txt'
    }
})
if ($unexpected.Count -gt 0) {
    $names = ($unexpected | ForEach-Object { $_.Name }) -join ', '
    throw "unexpected entries in staged luanti\mods: $names (only the four pinned mods are allowed)"
}
foreach ($entry in (Get-ChildItem -LiteralPath $modsDst -Force)) {
    if ($entry.Name -match '(?i)observer') {
        throw "observer mod is not allowed in the Recorder bundle: $($entry.Name)"
    }
}

Write-Host "[stage] copying validator"
New-Item -ItemType Directory -Force -Path (Join-Path $stage 'tools') | Out-Null
Copy-Item -LiteralPath $ValidatorExe -Destination (Join-Path $stage 'tools\ferncove.exe') -Force

if (-not $SkipExe) {
    Write-Host "[stage] copying recorder binary"
    Copy-Item -LiteralPath $recorderExe -Destination (Join-Path $stage 'ferncove-recorder.exe') -Force
}

Write-Host "[stage] copying license and notice files"
New-Item -ItemType Directory -Force -Path (Join-Path $stage 'licenses') | Out-Null
Copy-Item -LiteralPath (Join-Path $assets 'PRIVACY.txt') -Destination (Join-Path $stage 'PRIVACY.txt') -Force
Copy-Item -LiteralPath (Join-Path $licenses 'THIRD-PARTY.txt') -Destination (Join-Path $stage 'THIRD-PARTY.txt') -Force
Copy-Item -LiteralPath (Join-Path $licenses 'THIRD-PARTY.txt') -Destination (Join-Path $stage 'licenses\THIRD-PARTY.txt') -Force
Copy-Item -LiteralPath (Join-Path $assets 'LICENSE.txt') -Destination (Join-Path $stage 'LICENSE.txt') -Force
Copy-Item -LiteralPath (Join-Path $assets 'DATA_GRANT.txt') -Destination (Join-Path $stage 'DATA-GRANT.txt') -Force
Copy-Item -LiteralPath (Join-Path $licenses 'luanti-LICENSE.txt') -Destination (Join-Path $stage 'licenses\luanti-LICENSE.txt') -Force
$mc = Join-Path $LuantiSource 'games\mineclonia'
foreach ($f in 'LICENSE.txt','LEGAL.md','CREDITS.md') {
    $src = Join-Path $mc $f
    if (Test-Path -LiteralPath $src) {
        Copy-Item -LiteralPath $src -Destination (Join-Path $stage "licenses\mineclonia-$f") -Force
    }
}

$readme = @"
Ferncove Recorder $Release
=========================

A small local-first recorder for human play in Luanti (Mineclonia), so a
small AI can learn to play like a person. No account, no telemetry, no upload.

Quick start
  1. Keep this whole folder together. Do not move the .exe out of it.
  2. Run ferncove-recorder.exe.
  3. Read the one-page agreement, pick a display name, and click Agree & continue.
  4. Click Play a new world (or Continue playing). The game opens in its own
     window and starts recording automatically.
  5. Play however you want. No tasks, no goals, no timer.
  6. When you are done, click Stop & Save in Ferncove Recorder, press F8, or
     simply close the game window. Wait a few seconds for the check to finish.
  7. Optional: click Export a copy to create a .zip bundle you can send to the
     Ferncove project. Nothing is uploaded by the app itself.

Where things are stored
  Sessions and worlds: %LOCALAPPDATA%\Ferncove\Recorder
  Exported bundles:    a folder you choose (default: Documents\Ferncove Contributions)

Troubleshooting
  - If the window does not open, make sure luanti\bin\luanti.exe and
    tools\ferncove.exe exist next to ferncove-recorder.exe. The app verifies
    their SHA-256 hashes on start.
  - You can verify the package from a terminal:
      ferncove-recorder.exe verify
  - Developer smoke test (records a short take automatically):
      ferncove-recorder.exe smoke --data-dir <fresh-folder> --seconds 6

License
  The app and mods are MIT-licensed; see LICENSE.txt. The Ferncove Data Grant
  is in DATA-GRANT.txt and applies only to gameplay data you choose to export.
  Third-party notices are in THIRD-PARTY.txt and licenses\. Luanti and
  Mineclonia are independent open-source projects and are not affiliated with
  this app. The legacy Luanti mod IDs (miniagi_*) are kept for compatibility.
"@
[System.IO.File]::WriteAllText((Join-Path $stage 'README.txt'), $readme, (New-Object System.Text.UTF8Encoding($false)))

Write-Host "[stage] hashing files for VERSION.json"
$modHashes = [ordered]@{}
foreach ($m in 'miniagi_agent','miniagi_collector','miniagi_bridge','miniagi_recorder') {
    $modHashes[$m] = Get-TreeSha256 (Join-Path $luantiDst "mods\$m")
}
$versionObj = [ordered]@{
    format = 1
    release = $Release
    luanti = "5.18.1"
    mineclonia = "0.124.1"
    collector_protocol = 1
    recorder_schema = 2
    bundle_format = 1
    luanti_sha256 = Get-FileSha256 (Join-Path $luantiDst 'bin\luanti.exe')
    validator_sha256 = Get-FileSha256 (Join-Path $stage 'tools\ferncove.exe')
    mods = $modHashes
}
if (-not $SkipExe) {
    $versionObj['collector_sha256'] = Get-FileSha256 (Join-Path $stage 'ferncove-recorder.exe')
}
$versionJson = $versionObj | ConvertTo-Json -Depth 5
[System.IO.File]::WriteAllText((Join-Path $stage 'VERSION.json'), $versionJson, (New-Object System.Text.UTF8Encoding($false)))

$total = (Get-ChildItem -LiteralPath $stage -Recurse -File | Measure-Object Length -Sum)
Write-Host ("[stage] staged {0} files, {1:N1} MB -> {2}" -f $total.Count, ($total.Sum / 1MB), $stage)

if ($Zip) {
    $zipPath = Join-Path $OutDir "$name.zip"
    if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
    Write-Host "[stage] compressing $zipPath"
    Compress-Archive -Path $stage -DestinationPath $zipPath -CompressionLevel Optimal
    $zh = Get-FileSha256 $zipPath
    $zt = (Get-Item -LiteralPath $zipPath).Length
    [System.IO.File]::WriteAllText("$zipPath.sha256", "$zh  $name.zip`n", (New-Object System.Text.UTF8Encoding($false)))
    Write-Host ("[stage] zip {0:N1} MB sha256 {1}" -f ($zt / 1MB), $zh)
}
Write-Host "[stage] done"
