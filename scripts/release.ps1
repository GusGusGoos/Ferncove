# Package locally built Ferncove executables and stage the portable Recorder.
#
#   .\scripts\release.ps1 -Release 0.1.0 -LuantiSource C:\path\to\luanti `
#       -ValidatorExe C:\path\to\validator.exe
#   .\scripts\release.ps1 -Release 0.1.0 -SkipRecorder
#   .\scripts\release.ps1 -Release 0.1.0 -SkipRecorder -OutDir C:\temp\out
#
# -LuantiSource (or FERNCOVE_LUANTI_SOURCE) must point at a Luanti 5.18.1 tree
# with Mineclonia 0.124.1 installed when the Recorder is staged.
# -ValidatorExe (or FERNCOVE_VALIDATOR_EXE) supplies the dataset validator
# copied into tools\ferncove.exe in the Recorder package; it must be passed
# explicitly because the public repository does not contain Trainer.
#
# Writes ZIPs + SHA256SUMS.txt into release\ (ignored by git), or into -OutDir.
# Existing ZIPs are only replaced with -Force. Inputs are validated and local
# user-profile paths are rejected; rebuild with scripts\build-release.ps1 first.
# Nothing is pushed or uploaded.
param(
    [string]$Release = "0.1.0",
    [string]$OutDir = "",
    [string]$LuantiSource = "",
    [string]$ValidatorExe = "",
    [switch]$Force,
    [switch]$SkipRecorder
)

$ErrorActionPreference = 'Stop'
if ($Release -notmatch '^[0-9A-Za-z][0-9A-Za-z._-]*$') {
    throw "invalid -Release '$Release' (use letters, digits, dot, dash or underscore; start with a letter or digit)"
}

$here = $PSScriptRoot
$root = (Resolve-Path -LiteralPath (Join-Path $here '..')).Path
$apps = Join-Path $root 'apps'
if (-not $OutDir) { $OutDir = Join-Path $root 'release' }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path -LiteralPath $OutDir).Path
Add-Type -AssemblyName System.IO.Compression.FileSystem

$ExcludedDirNames = @(
    '.git', 'target', 'dist', 'release', 'runs', 'datasets', 'data', 'refweights',
    'reference', 'worlds', 'relay-state', 'review-state', '__pycache__',
    'node_modules'
)
$ExcludedFilePatterns = @(
    '*.pdb', '*.log', '*.jsonl', '*.ndjson', '*.jsonl.tmp', '*.tmp',
    '*.zip', '*.zip.part', '*.zip.sha256', '*.d', '*.rlib', '*.rmeta',
    '*.token', '*.key', '*.pem', '*.pfx', '.env', '.env.*',
    'observe-cred.json', '*.local', '*.local.conf', 'secrets.*'
)
$PathScanExtensions = @(
    '.exe', '.dll', '.json', '.txt', '.md', '.lua', '.conf', '.ps1',
    '.html', '.css', '.js', '.xml', '.yml', '.yaml', '.toml', '.ini', '.cfg'
)

function Get-FileSha256([string]$path) {
    return (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Test-ExcludedFileName([string]$name) {
    foreach ($pattern in $ExcludedFilePatterns) {
        if ($name -like $pattern) { return $true }
    }
    return $false
}

function Test-ExcludedRelPath([string]$relPath) {
    $parts = @($relPath -split '[\\/]')
    if ($parts.Count -gt 1) {
        for ($i = 0; $i -lt ($parts.Count - 1); $i++) {
            if ($ExcludedDirNames -contains $parts[$i].ToLowerInvariant()) { return $true }
        }
    }
    return $false
}

function Copy-Tree([string]$src, [string]$dst) {
    if (-not (Test-Path -LiteralPath $src -PathType Container)) { throw "missing source directory: $src" }
    $srcRoot = (Resolve-Path -LiteralPath $src).Path
    New-Item -ItemType Directory -Force -Path $dst | Out-Null
    $items = @(Get-ChildItem -LiteralPath $srcRoot -Recurse -Force)
    foreach ($item in $items) {
        $rel = $item.FullName.Substring($srcRoot.Length + 1)
        if (Test-ExcludedRelPath $rel) { continue }
        $target = Join-Path $dst $rel
        if ($item.PSIsContainer) {
            if ($ExcludedDirNames -contains $item.Name.ToLowerInvariant()) { continue }
            New-Item -ItemType Directory -Force -Path $target | Out-Null
        } else {
            if (Test-ExcludedFileName $item.Name) { continue }
            $parent = Split-Path -Parent $target
            if (-not (Test-Path -LiteralPath $parent)) { New-Item -ItemType Directory -Force -Path $parent | Out-Null }
            Copy-Item -LiteralPath $item.FullName -Destination $target -Force
        }
    }
}

function Assert-SafePackTree([string]$packRoot) {
    if (-not (Test-Path -LiteralPath $packRoot -PathType Container)) { throw "missing staged folder: $packRoot" }
    $profilePath = $env:USERPROFILE
    $items = @(Get-ChildItem -LiteralPath $packRoot -Recurse -Force)
    foreach ($item in $items) {
        $rel = $item.FullName.Substring($packRoot.Length + 1)
        if (Test-ExcludedRelPath $rel) { throw "excluded path in release pack: $rel" }
        if ($item.PSIsContainer) {
            if ($ExcludedDirNames -contains $item.Name.ToLowerInvariant()) {
                throw "excluded folder in release pack: $rel"
            }
            continue
        }
        if (Test-ExcludedFileName $item.Name) { throw "excluded file in release pack: $rel" }
        if ($profilePath) {
            $ext = [System.IO.Path]::GetExtension($item.Name).ToLowerInvariant()
            if ($PathScanExtensions -contains $ext) {
                $bytes = [System.IO.File]::ReadAllBytes($item.FullName)
                $utf8Text = [System.Text.Encoding]::UTF8.GetString($bytes)
                $hit = $utf8Text.IndexOf($profilePath, [System.StringComparison]::OrdinalIgnoreCase) -ge 0
                if (-not $hit -and ($ext -eq '.exe' -or $ext -eq '.dll')) {
                    $utf16Text = [System.Text.Encoding]::Unicode.GetString($bytes)
                    $hit = $utf16Text.IndexOf($profilePath, [System.StringComparison]::OrdinalIgnoreCase) -ge 0
                }
                if ($hit) {
                    throw "release pack file embeds the local user profile path: $rel (rebuild with scripts\build-release.ps1)"
                }
            }
        }
    }
}

function Assert-PackEntry([string]$rootDir, [string]$rel) {
    $p = Join-Path $rootDir $rel
    if (-not (Test-Path -LiteralPath $p)) { throw "missing expected release entry: $rel (in $rootDir)" }
}

function Add-PackFile {
    param(
        [string]$PackRoot,
        [hashtable]$Seen,
        [string]$Source,
        [string]$Name,
        [string]$Context
    )
    if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) {
        throw "missing release input file for ${Context}: $Source"
    }
    if (-not $Name) { $Name = Split-Path -Leaf $Source }
    if ($Name -match '[\\/]') { throw "invalid pack file name '$Name' for $Source" }
    if ($Seen.ContainsKey($Name)) {
        throw "duplicate pack file name '$Name' in $Context (sources: $($Seen[$Name]) and $Source)"
    }
    $Seen[$Name] = $Source
    Copy-Item -LiteralPath $Source -Destination (Join-Path $PackRoot $Name) -Force
}

function Add-PackDir {
    param(
        [string]$PackRoot,
        [hashtable]$Seen,
        [string]$Source,
        [string]$Name,
        [string]$Context
    )
    if (-not (Test-Path -LiteralPath $Source -PathType Container)) {
        throw "missing release input directory for ${Context}: $Source"
    }
    if (-not $Name) { $Name = Split-Path -Leaf $Source }
    if ($Seen.ContainsKey($Name)) {
        throw "duplicate pack entry '$Name' in $Context (sources: $($Seen[$Name]) and $Source)"
    }
    $Seen[$Name] = $Source
    Copy-Tree $Source (Join-Path $PackRoot $Name)
}

function Assert-NewFile([string]$path) {
    if ((Test-Path -LiteralPath $path) -and -not $Force) {
        throw "output exists: $path (pass -Force to replace)"
    }
}

$names = New-Object System.Collections.Generic.List[string]
$names.Add("Ferncove-Review-$Release-windows-x64.zip")
$names.Add("Ferncove-Player-$Release-windows-x64.zip")
$names.Add("Ferncove-Relay-$Release-windows-x64.zip")
if (-not $SkipRecorder) { $names.Add("Ferncove-Recorder-$Release.zip") }
foreach ($n in $names) { Assert-NewFile (Join-Path $OutDir $n) }
if (-not $SkipRecorder) {
    Assert-NewFile (Join-Path $OutDir "Ferncove-Recorder-$Release.zip.sha256")
}
Assert-NewFile (Join-Path $OutDir 'SHA256SUMS.txt')

$staging = Join-Path $OutDir ("_staging-" + $Release + "-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
New-Item -ItemType Directory -Force -Path $staging | Out-Null
$generatedZips = New-Object System.Collections.Generic.List[string]

function New-AppPack {
    param(
        [string]$AppTitle,
        [string]$ExePath,
        [object[]]$ExtraFiles = @(),
        [string[]]$ExtraDirs = @()
    )
    if (-not (Test-Path -LiteralPath $ExePath -PathType Leaf)) { throw "missing built executable: $ExePath" }
    $folderName = "$AppTitle-$Release"
    $packRoot = Join-Path $staging $folderName
    New-Item -ItemType Directory -Force -Path $packRoot | Out-Null
    $seen = @{}
    Add-PackFile -PackRoot $packRoot -Seen $seen -Source $ExePath -Name "" -Context $AppTitle
    Add-PackFile -PackRoot $packRoot -Seen $seen -Source (Join-Path $root 'LICENSE') -Name 'LICENSE' -Context $AppTitle
    Add-PackFile -PackRoot $packRoot -Seen $seen -Source (Join-Path $root 'THIRD-PARTY-NOTICES.md') -Name 'THIRD-PARTY-NOTICES.md' -Context $AppTitle
    foreach ($item in $ExtraFiles) {
        if ($item -is [hashtable]) {
            if (-not $item.ContainsKey('Path') -or -not $item.ContainsKey('Name')) {
                throw "invalid ExtraFiles mapping in ${AppTitle}: expected @{ Path = ...; Name = ... }"
            }
            Add-PackFile -PackRoot $packRoot -Seen $seen -Source ([string]$item['Path']) -Name ([string]$item['Name']) -Context $AppTitle
        } else {
            Add-PackFile -PackRoot $packRoot -Seen $seen -Source ([string]$item) -Name "" -Context $AppTitle
        }
    }
    foreach ($d in $ExtraDirs) {
        Add-PackDir -PackRoot $packRoot -Seen $seen -Source ([string]$d) -Name "" -Context $AppTitle
    }
    return @{ Folder = $folderName; PackRoot = $packRoot }
}

function Compress-Pack([string]$FolderName, [string]$ZipName) {
    $packRoot = Join-Path $staging $FolderName
    Assert-SafePackTree $packRoot
    $zipPath = Join-Path $OutDir $ZipName
    Write-Host "[release] zipping $ZipName"
    if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
    Compress-Archive -Path $packRoot -DestinationPath $zipPath -CompressionLevel Optimal
    $zip = [System.IO.Compression.ZipFile]::OpenRead($zipPath)
    try {
        if ($zip.Entries.Count -eq 0) { throw "empty archive: $zipPath" }
    } finally {
        $zip.Dispose()
    }
    $generatedZips.Add($zipPath)
}

try {
    $pack = New-AppPack -AppTitle 'Ferncove-Review' -ExePath (Join-Path $apps 'reviewer\target\release\ferncove-review.exe') `
        -ExtraFiles @(
            (Join-Path $apps 'reviewer\README.md'),
            (Join-Path $root 'docs\ARCHITECTURE.md'),
            (Join-Path $root 'docs\DATA.md'),
            (Join-Path $root 'docs\BUILDING.md'),
            (Join-Path $root 'docs\DATASETS.md'),
            (Join-Path $root 'docs\REVIEWER.md'),
            (Join-Path $root 'docs\REMOTE.md'),
            (Join-Path $root 'docs\RELEASING.md')
        )
    Compress-Pack $pack.Folder "Ferncove-Review-$Release-windows-x64.zip"

    $pack = New-AppPack -AppTitle 'Ferncove-Player' -ExePath (Join-Path $apps 'player\target\release\ferncove-player.exe') `
        -ExtraFiles @((Join-Path $apps 'player\README.md')) `
        -ExtraDirs @((Join-Path $apps 'player\scripts'))
    Compress-Pack $pack.Folder "Ferncove-Player-$Release-windows-x64.zip"

    Write-Host "[release] staging relay server pack"
    $relayPackStage = Join-Path $staging 'server-pack'
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $apps 'relay\scripts\stage-server-pack.ps1') -OutDir $relayPackStage -Release $Release
    $code = $LASTEXITCODE
    if ($code -ne 0) { throw "relay server-pack staging failed with exit code $code" }
    foreach ($rel in @('VERSION.json', 'SHA256SUMS.txt', 'mods\miniagi_agent\mod.conf', 'mods\miniagi_bridge\mod.conf', 'mods\ferncove_observer\mod.conf')) {
        Assert-PackEntry $relayPackStage $rel
    }
    $pack = New-AppPack -AppTitle 'Ferncove-Relay' -ExePath (Join-Path $apps 'relay\target\release\ferncove-relay.exe') `
        -ExtraFiles @(
            (Join-Path $apps 'relay\README.md'),
            (Join-Path $root 'docs\REMOTE.md'),
            (Join-Path $root 'docs\ARCHITECTURE.md'),
            (Join-Path $root 'docs\DATA.md'),
            (Join-Path $root 'docs\DATASETS.md'),
            (Join-Path $root 'docs\REVIEWER.md'),
            (Join-Path $root 'docs\BUILDING.md'),
            (Join-Path $root 'docs\RELEASING.md')
        ) `
        -ExtraDirs @((Join-Path $apps 'relay\server-pack.example'), (Join-Path $apps 'relay\mods'), (Join-Path $apps 'relay\scripts'), $relayPackStage)
    Compress-Pack $pack.Folder "Ferncove-Relay-$Release-windows-x64.zip"

    if (-not $SkipRecorder) {
        Write-Host "[release] staging portable Recorder"
        $stageOut = Join-Path $staging 'recorder-stage'
        New-Item -ItemType Directory -Force -Path $stageOut | Out-Null
        $stageArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $apps 'recorder\scripts\stage.ps1'), '-Zip', '-Release', $Release, '-OutDir', $stageOut)
        $luanti = if ($LuantiSource) { $LuantiSource } else { $env:FERNCOVE_LUANTI_SOURCE }
        if ($luanti) { $stageArgs += @('-LuantiSource', $luanti) }
        if ($ValidatorExe) { $stageArgs += @('-ValidatorExe', $ValidatorExe) }
        & powershell @stageArgs
        $code = $LASTEXITCODE
        if ($code -ne 0) { throw "recorder stage failed with exit code $code" }
        $recZipName = "Ferncove-Recorder-$Release.zip"
        $recShaName = "$recZipName.sha256"
        foreach ($f in @($recZipName, $recShaName)) {
            if (-not (Test-Path -LiteralPath (Join-Path $stageOut $f) -PathType Leaf)) {
                throw "recorder stage did not produce $f"
            }
        }
        $recStagedDir = Join-Path $stageOut "Ferncove-Recorder-$Release"
        if (-not (Test-Path -LiteralPath $recStagedDir -PathType Container)) {
            throw "missing staged Recorder folder: $recStagedDir"
        }
        foreach ($rel in @(
            'README.txt', 'VERSION.json', 'LICENSE.txt', 'DATA-GRANT.txt', 'PRIVACY.txt',
            'THIRD-PARTY.txt', 'ferncove-recorder.exe', 'tools\ferncove.exe',
            'licenses\THIRD-PARTY.txt', 'licenses\luanti-LICENSE.txt',
            'licenses\mineclonia-LICENSE.txt', 'licenses\mineclonia-LEGAL.md', 'licenses\mineclonia-CREDITS.md',
            'luanti\bin\luanti.exe', 'luanti\fonts\Arimo-LICENSE.txt',
            'luanti\fonts\Cousine-LICENSE.txt', 'luanti\fonts\DroidSansFallbackFull-LICENSE.txt'
        )) {
            Assert-PackEntry $recStagedDir $rel
        }
        Assert-SafePackTree $recStagedDir
        foreach ($f in @($recZipName, $recShaName)) {
            Copy-Item -LiteralPath (Join-Path $stageOut $f) -Destination (Join-Path $OutDir $f) -Force
        }
        $generatedZips.Add((Join-Path $OutDir $recZipName))
    }

    $lines = @()
    foreach ($z in ($generatedZips | Sort-Object)) {
        if (-not (Test-Path -LiteralPath $z -PathType Leaf)) { throw "missing generated archive: $z" }
        $lines += ("{0}  {1}" -f (Get-FileSha256 $z), (Split-Path -Leaf $z))
    }
    if ($lines.Count -eq 0) { throw "no archives were generated" }
    $sumsPath = Join-Path $OutDir 'SHA256SUMS.txt'
    [System.IO.File]::WriteAllText($sumsPath, ($lines -join "`n") + "`n", (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "[release] wrote $($lines.Count) archives + SHA256SUMS.txt -> $OutDir"
}
finally {
    if ($staging -and (Test-Path -LiteralPath $staging)) {
        Remove-Item -LiteralPath $staging -Recurse -Force
    }
}
