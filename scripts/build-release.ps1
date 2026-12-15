# Build release binaries for the selected Ferncove apps with the local user
# profile and checkout paths remapped out of panic/debug metadata.
#
#   .\scripts\build-release.ps1
#   .\scripts\build-release.ps1 -Apps reviewer,relay
#
# This does not push or upload anything. None of the public apps need a GPU.
# Remap entries are passed through CARGO_ENCODED_RUSTFLAGS so paths with spaces
# work. The default prefix uses USERPROFILE dynamically so no machine account
# name is stored in the repository.
param(
    [string[]]$Apps = @('recorder', 'reviewer', 'player', 'relay'),
    [string]$RemapFrom = "",
    [string]$RemapTo = "/build"
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if ([string]::IsNullOrWhiteSpace($RemapFrom)) {
    $RemapFrom = $env:USERPROFILE
}
if ([string]::IsNullOrWhiteSpace($RemapFrom)) {
    throw "USERPROFILE is empty; pass -RemapFrom or set RUSTFLAGS yourself"
}
if ([string]::IsNullOrWhiteSpace($RemapTo)) {
    throw "-RemapTo must not be empty"
}
if (-not $Apps -or $Apps.Count -eq 0) {
    throw "no apps selected"
}
if (-not [string]::IsNullOrWhiteSpace($env:CARGO_ENCODED_RUSTFLAGS)) {
    throw "CARGO_ENCODED_RUSTFLAGS is already set; unset it or fold your flags into RUSTFLAGS before running this helper"
}

$flags = New-Object System.Collections.Generic.List[string]
if (-not [string]::IsNullOrWhiteSpace($env:RUSTFLAGS)) {
    foreach ($token in ($env:RUSTFLAGS -split '\s+')) {
        if ($token) { $flags.Add($token) }
    }
}

$remapPairs = New-Object System.Collections.Generic.List[string]
$rootTrim = $root.TrimEnd('\', '/')
$fromTrim = $RemapFrom.TrimEnd('\', '/')
if ($fromTrim -ieq $rootTrim) {
    $remapPairs.Add("$rootTrim=$RemapTo")
} else {
    $remapPairs.Add("$rootTrim=/src/ferncove")
    $remapPairs.Add("$fromTrim=$RemapTo")
}
$extraRemaps = @(
    @{ Path = $env:CARGO_HOME; To = '/cargo' },
    @{ Path = $env:RUSTUP_HOME; To = '/rustup' }
)
foreach ($extra in $extraRemaps) {
    if ([string]::IsNullOrWhiteSpace($extra['Path'])) { continue }
    $candidate = ([string]$extra['Path']).TrimEnd('\', '/')
    if (-not $candidate) { continue }
    $already = $false
    foreach ($pair in $remapPairs) {
        $existing = ($pair -split '=', 2)[0]
        if ($existing.TrimEnd('\', '/') -ieq $candidate) { $already = $true; break }
    }
    if (-not $already) { $remapPairs.Add("$candidate=$($extra['To'])") }
}
foreach ($pair in $remapPairs) {
    $flags.Add("--remap-path-prefix=$pair")
}

$env:CARGO_ENCODED_RUSTFLAGS = ($flags -join [char]31)
Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
Write-Host "[build] remap flags: $(($remapPairs | ForEach-Object { "--remap-path-prefix=$_" }) -join ' ')"

foreach ($app in $Apps) {
    if ([string]::IsNullOrWhiteSpace($app)) { continue }
    $dir = Join-Path $root "apps\$app"
    if (-not (Test-Path -LiteralPath (Join-Path $dir 'Cargo.toml'))) {
        throw "unknown app '$app' (expected apps\$app\Cargo.toml)"
    }
    Push-Location -LiteralPath $dir
    try {
        Write-Host "[build] ${app}: cargo build --release"
        & cargo build --release
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed for $app with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}
Write-Host "[build] done: $($Apps -join ', ')"
