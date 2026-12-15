<#
.SYNOPSIS
  Stage the Luanti server-pack mods and checksums for the Ferncove relay observer.

.DESCRIPTION
  Copies the source-only mod directories into apps/relay/dist/server-pack/mods:
    - apps/recorder/mods/miniagi_agent (canonical source of truth)
    - apps/recorder/mods/miniagi_bridge
    - apps/relay/mods/ferncove_observer
  Writes VERSION.json and SHA256SUMS.txt.  Copies no tokens, credentials, worlds,
  configs or observation data.  Sources outside apps/relay are read-only.

.EXAMPLE
  .\scripts\stage-server-pack.ps1
#>
param(
    [string]$AgentModsDir = "",
    [string]$OutDir = "",
    [string]$Release = "0.1.0"
)

$ErrorActionPreference = "Stop"
if ($Release -notmatch '^[0-9A-Za-z][0-9A-Za-z._-]*$') {
    throw "invalid -Release '$Release' (use letters, digits, dot, dash or underscore; start with a letter or digit)"
}

$relayRoot = Split-Path -Parent $PSScriptRoot
$apps = Split-Path -Parent $relayRoot
if ([string]::IsNullOrWhiteSpace($AgentModsDir)) {
    $AgentModsDir = Join-Path $apps "recorder\mods"
}
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $relayRoot "dist\server-pack"
}

$sources = @(
    @{ Name = "miniagi_agent";    Path = (Join-Path $AgentModsDir "miniagi_agent") },
    @{ Name = "miniagi_bridge";   Path = (Join-Path $AgentModsDir "miniagi_bridge") },
    @{ Name = "ferncove_observer"; Path = (Join-Path $relayRoot "mods\ferncove_observer") }
)

foreach ($src in $sources) {
    if (-not (Test-Path -LiteralPath (Join-Path $src.Path "mod.conf"))) {
        throw "Mod source not found or missing mod.conf: $($src.Path)"
    }
}

$modsOut = Join-Path $OutDir "mods"
if (Test-Path -LiteralPath $modsOut) {
    Remove-Item -LiteralPath $modsOut -Recurse -Force
}
foreach ($meta in @("VERSION.json", "SHA256SUMS.txt")) {
    $metaPath = Join-Path $OutDir $meta
    if (Test-Path -LiteralPath $metaPath) {
        Remove-Item -LiteralPath $metaPath -Force
    }
}
New-Item -ItemType Directory -Force -Path $modsOut | Out-Null

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$modEntries = @()
foreach ($src in $sources) {
    Copy-Item -LiteralPath $src.Path -Destination $modsOut -Recurse -Force
    $copiedDir = Join-Path $modsOut $src.Name
    if (-not (Test-Path -LiteralPath (Join-Path $copiedDir "mod.conf"))) {
        throw "Staged mod is missing mod.conf: $copiedDir"
    }
    $files = @(Get-ChildItem -LiteralPath $copiedDir -Recurse -File | Sort-Object FullName)
    $bytes = ($files | Measure-Object -Property Length -Sum).Sum
    $modEntries += [ordered]@{
        name  = $src.Name
        files = $files.Count
        bytes = if ($null -eq $bytes) { 0 } else { [int64]$bytes }
    }
}

$versionDoc = [ordered]@{
    name        = "ferncove-relay-server-pack"
    version     = $Release
    protocol    = 1
    obs_schema  = 2
    created_utc = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
    mods        = $modEntries
}
$versionJson = $versionDoc | ConvertTo-Json -Depth 6
[System.IO.File]::WriteAllText((Join-Path $OutDir "VERSION.json"), $versionJson + "`n", $utf8NoBom)

# SHA-256 list for every staged file except the checksum list itself.
$packFull = [System.IO.Path]::GetFullPath($OutDir)
$allFiles = @(Get-ChildItem -LiteralPath $OutDir -Recurse -File | Where-Object { $_.Name -ne "SHA256SUMS.txt" })
$lines = @()
foreach ($f in ($allFiles | Sort-Object FullName)) {
    $full = [System.IO.Path]::GetFullPath($f.FullName)
    $rel = $full.Substring($packFull.Length).TrimStart('\', '/') -replace '\\', '/'
    $hash = (Get-FileHash -LiteralPath $full -Algorithm SHA256).Hash.ToLowerInvariant()
    $lines += "$hash  $rel"
}
[System.IO.File]::WriteAllText((Join-Path $OutDir "SHA256SUMS.txt"), ($lines -join "`n") + "`n", $utf8NoBom)

Write-Host "staged $($sources.Count) mods, $($lines.Count) files -> $OutDir"
Write-Host "  VERSION.json $(Join-Path $OutDir 'VERSION.json')"
Write-Host "  SHA256SUMS.txt $(Join-Path $OutDir 'SHA256SUMS.txt')"
[pscustomobject]@{
    OutDir      = $OutDir
    FileCount   = $lines.Count
    VersionJson = (Join-Path $OutDir "VERSION.json")
    Sha256List  = (Join-Path $OutDir "SHA256SUMS.txt")
}
