# Build release binaries for the selected Ferncove apps with the local user
# profile path remapped out of panic/debug metadata.
#
#   .\scripts\build-release.ps1
#   .\scripts\build-release.ps1 -Apps reviewer,relay
#
# This does not push or upload anything. The remap uses the current USERPROFILE
# dynamically so no machine account name is stored in the repository.
param(
    [string[]]$Apps = @('recorder', 'reviewer', 'player', 'relay'),
    [string]$RemapFrom = "",
    [string]$RemapTo = "/build"
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if ([string]::IsNullOrWhiteSpace($RemapFrom)) {
    $RemapFrom = $env:USERPROFILE
}
if ([string]::IsNullOrWhiteSpace($RemapFrom)) {
    throw "USERPROFILE is empty; pass -RemapFrom or set RUSTFLAGS yourself"
}

$prefix = if ([string]::IsNullOrWhiteSpace($env:RUSTFLAGS)) { "" } else { "$($env:RUSTFLAGS) " }
$env:RUSTFLAGS = $prefix + "--remap-path-prefix=$RemapFrom=$RemapTo"
Write-Host "[build] RUSTFLAGS=$($env:RUSTFLAGS)"

foreach ($app in $Apps) {
    $dir = Join-Path $root "apps\$app"
    if (-not (Test-Path -LiteralPath (Join-Path $dir 'Cargo.toml'))) {
        throw "unknown app '$app' (expected apps\$app\Cargo.toml)"
    }
    Push-Location $dir
    try {
        Write-Host "[build] ${app}: cargo build --release"
        cargo build --release
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed for $app with exit code $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}
Write-Host "[build] done: $($Apps -join ', ')"
