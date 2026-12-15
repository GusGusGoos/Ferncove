# Package locally built Ferncove executables and stage the portable Recorder.
#
#   .\scripts\release.ps1 -Release 0.1.0 -SkipRecorder
#   .\scripts\release.ps1 -Release 0.1.0 -LuantiSource C:\path\to\luanti `
#       -ValidatorExe C:\path\to\validator.exe
#
# -LuantiSource (or FERNCOVE_LUANTI_SOURCE) must point at a Luanti 5.18.1 tree
# with Mineclonia 0.124.1 installed when the Recorder is staged.
# -ValidatorExe (or FERNCOVE_VALIDATOR_EXE) supplies the dataset validator copied
# into tools\ferncove.exe in the Recorder package.
#
# Writes ZIPs + SHA256SUMS.txt into release\ (ignored by git). Existing ZIPs
# are only replaced with -Force. Nothing is pushed or uploaded.
param(
    [string]$Release = "0.1.0",
    [string]$OutDir = "",
    [string]$LuantiSource = "",
    [string]$ValidatorExe = "",
    [switch]$Force,
    [switch]$SkipRecorder
)

$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$root = (Resolve-Path (Join-Path $here '..')).Path
$apps = Join-Path $root 'apps'
if (-not $OutDir) { $OutDir = Join-Path $root 'release' }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path

function Get-FileSha256([string]$path) {
    return (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Copy-Tree([string]$src, [string]$dst) {
    if (-not (Test-Path -LiteralPath $src)) { throw "missing source: $src" }
    $srcRoot = (Resolve-Path -LiteralPath $src).Path
    New-Item -ItemType Directory -Force -Path $dst | Out-Null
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

function Assert-NewFile([string]$path) {
    if ((Test-Path -LiteralPath $path) -and -not $Force) {
        throw "output exists: $path (pass -Force to replace)"
    }
}

$names = @(
    "Ferncove-Review-$Release-windows-x64.zip",
    "Ferncove-Player-$Release-windows-x64.zip",
    "Ferncove-Relay-$Release-windows-x64.zip"
)
if (-not $SkipRecorder) { $names += "Ferncove-Recorder-$Release.zip" }
foreach ($n in $names) { Assert-NewFile (Join-Path $OutDir $n) }
Assert-NewFile (Join-Path $OutDir 'SHA256SUMS.txt')

$staging = Join-Path $OutDir ("_staging-" + $Release)
if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force }
New-Item -ItemType Directory -Force -Path $staging | Out-Null

function New-AppPack {
    param(
        [string]$AppTitle,
        [string]$ExePath,
        [string[]]$ExtraFiles,
        [string[]]$ExtraDirs
    )
    if (-not (Test-Path -LiteralPath $ExePath)) { throw "missing built executable: $ExePath" }
    $folderName = "$AppTitle-$Release"
    $packRoot = Join-Path $staging $folderName
    New-Item -ItemType Directory -Force -Path $packRoot | Out-Null
    Copy-Item -LiteralPath $ExePath -Destination (Join-Path $packRoot (Split-Path -Leaf $ExePath)) -Force
    Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination (Join-Path $packRoot 'LICENSE') -Force
    Copy-Item -LiteralPath (Join-Path $root 'THIRD-PARTY-NOTICES.md') -Destination (Join-Path $packRoot 'THIRD-PARTY-NOTICES.md') -Force
    foreach ($f in $ExtraFiles) {
        if (Test-Path -LiteralPath $f) { Copy-Item -LiteralPath $f -Destination (Join-Path $packRoot (Split-Path -Leaf $f)) -Force }
    }
    foreach ($d in $ExtraDirs) {
        if (Test-Path -LiteralPath $d) {
            $leaf = Split-Path -Leaf $d
            $dst = Join-Path $packRoot $leaf
            if (Test-Path -LiteralPath $dst) { Remove-Item -LiteralPath $dst -Recurse -Force }
            Copy-Tree $d $dst
        }
    }
    return @{ Folder = $folderName; PackRoot = $packRoot }
}

function Compress-Pack([string]$FolderName, [string]$ZipName) {
    $packRoot = Join-Path $staging $FolderName
    $zipPath = Join-Path $OutDir $ZipName
    Write-Host "[release] zipping $ZipName"
    if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
    Compress-Archive -Path $packRoot -DestinationPath $zipPath -CompressionLevel Optimal
}

try {
    $pack = New-AppPack -AppTitle 'Ferncove-Review' -ExePath (Join-Path $apps 'reviewer\target\release\ferncove-review.exe') `
        -ExtraFiles @((Join-Path $apps 'reviewer\README.md'), (Join-Path $root 'docs\DATA.md'), (Join-Path $root 'docs\BUILDING.md'))
    Compress-Pack $pack.Folder "Ferncove-Review-$Release-windows-x64.zip"

    $pack = New-AppPack -AppTitle 'Ferncove-Player' -ExePath (Join-Path $apps 'player\target\release\ferncove-player.exe') `
        -ExtraFiles @((Join-Path $apps 'player\README.md')) `
        -ExtraDirs @((Join-Path $apps 'player\scripts'))
    Compress-Pack $pack.Folder "Ferncove-Player-$Release-windows-x64.zip"

    Write-Host "[release] staging relay server pack"
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $apps 'relay\scripts\stage-server-pack.ps1')
    $pack = New-AppPack -AppTitle 'Ferncove-Relay' -ExePath (Join-Path $apps 'relay\target\release\ferncove-relay.exe') `
        -ExtraFiles @((Join-Path $apps 'relay\README.md'), (Join-Path $root 'docs\REMOTE.md')) `
        -ExtraDirs @((Join-Path $apps 'relay\server-pack.example'), (Join-Path $apps 'relay\mods'), (Join-Path $apps 'relay\scripts'), (Join-Path $apps 'relay\dist\server-pack'))
    Compress-Pack $pack.Folder "Ferncove-Relay-$Release-windows-x64.zip"

    if (-not $SkipRecorder) {
        Write-Host "[release] staging portable Recorder"
        $stageOut = Join-Path $staging 'recorder-stage'
        $stageArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $apps 'recorder\scripts\stage.ps1'), '-Zip', '-Release', $Release, '-OutDir', $stageOut)
        $luanti = if ($LuantiSource) { $LuantiSource } else { $env:FERNCOVE_LUANTI_SOURCE }
        if ($luanti) { $stageArgs += @('-LuantiSource', $luanti) }
        $validator = if ($ValidatorExe) { $ValidatorExe } else { $env:FERNCOVE_VALIDATOR_EXE }
        if ($validator) { $stageArgs += @('-ValidatorExe', $validator) }
        & powershell @stageArgs
        $code = $LASTEXITCODE
        if ($code -ne 0) { throw "recorder stage failed with exit code $code" }
        foreach ($f in "Ferncove-Recorder-$Release.zip", "Ferncove-Recorder-$Release.zip.sha256") {
            $src = Join-Path $stageOut $f
            if (-not (Test-Path -LiteralPath $src)) { throw "recorder stage did not produce $f" }
            Copy-Item -LiteralPath $src -Destination (Join-Path $OutDir $f) -Force
        }
    }

    $zipFiles = Get-ChildItem -LiteralPath $OutDir -File -Filter '*.zip' | Where-Object { $_.Name -like "*-$Release*" -or $_.Name -eq "Ferncove-Recorder-$Release.zip" } | Sort-Object Name
    $lines = @()
    foreach ($z in $zipFiles) {
        $lines += ("{0}  {1}" -f (Get-FileSha256 $z.FullName), $z.Name)
    }
    $sumsPath = Join-Path $OutDir 'SHA256SUMS.txt'
    [System.IO.File]::WriteAllText($sumsPath, ($lines -join "`n") + "`n", (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "[release] wrote $($zipFiles.Count) archives + SHA256SUMS.txt -> $OutDir"
}
finally {
    if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force }
}
