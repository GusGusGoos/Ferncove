# Fast CPU-only repository hygiene check (run locally and by CI).
#
#   .\scripts\check-repo-hygiene.ps1
#
# Rejects raw datasets, runs, bundles, archives, build outputs, logs, PDBs and
# credentials from tracked files, verifies ignore rules for the fixture files,
# checks the notices encoding, and parse-checks every PowerShell script.
param()

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path

function Fail([string]$message) {
    throw "hygiene: $message"
}

# 1. PowerShell syntax for every script in the source tree.
$skipDirNames = @('.git', 'target', 'dist', 'release', 'node_modules', '__pycache__')
$ps1Files = @(Get-ChildItem -LiteralPath $root -Recurse -File -Filter '*.ps1' | Where-Object {
    $rel = $_.FullName.Substring($root.Length + 1)
    $parts = @($rel -split '[\\/]')
    $skip = $false
    for ($i = 0; $i -lt ($parts.Count - 1); $i++) {
        if ($skipDirNames -contains $parts[$i].ToLowerInvariant()) { $skip = $true; break }
    }
    -not $skip
})
foreach ($file in $ps1Files) {
    $tokens = $null
    $errors = $null
    [void][System.Management.Automation.Language.Parser]::ParseFile($file.FullName, [ref]$tokens, [ref]$errors)
    if ($errors -and $errors.Count -gt 0) {
        $first = $errors[0]
        Fail ("PowerShell parse error in {0}:{1}: {2}" -f $file.FullName, $first.Extent.StartLineNumber, $first.Message)
    }
}
Write-Host "[hygiene] parsed $($ps1Files.Count) PowerShell scripts"

# 2. Third-party notices must be valid UTF-8 without a BOM.
$noticesPath = Join-Path $root 'THIRD-PARTY-NOTICES.md'
if (-not (Test-Path -LiteralPath $noticesPath -PathType Leaf)) {
    Fail "missing THIRD-PARTY-NOTICES.md"
}
$noticesBytes = [System.IO.File]::ReadAllBytes($noticesPath)
if ($noticesBytes.Length -ge 3 -and $noticesBytes[0] -eq 0xEF -and $noticesBytes[1] -eq 0xBB -and $noticesBytes[2] -eq 0xBF) {
    Fail "THIRD-PARTY-NOTICES.md must be UTF-8 without BOM"
}
try {
    $strictUtf8 = New-Object System.Text.UTF8Encoding($false, $true)
    [void]$strictUtf8.GetString($noticesBytes)
} catch {
    Fail "THIRD-PARTY-NOTICES.md is not valid UTF-8"
}
Write-Host "[hygiene] THIRD-PARTY-NOTICES.md is valid UTF-8 without BOM"

# 3. Git-based tracked file and ignore checks (skipped outside a git checkout).
& git -C $root rev-parse --is-inside-work-tree *> $null
if ($LASTEXITCODE -ne 0) {
    Write-Host "[hygiene] not a git checkout; skipped tracked-file checks"
    exit 0
}

function Invoke-Git([string[]]$gitArgs) {
    $output = & git -C $root @gitArgs 2>$null
    if ($LASTEXITCODE -ne 0) {
        Fail ("git {0} failed with exit code {1}" -f ($gitArgs -join ' '), $LASTEXITCODE)
    }
    return @($output)
}

$ignoredTracked = @(Invoke-Git @('ls-files', '-c', '-i', '--exclude-standard'))
if ($ignoredTracked.Count -gt 0) {
    Fail ("tracked files match .gitignore: " + (($ignoredTracked | Select-Object -First 8) -join ', '))
}

$tracked = @(Invoke-Git @('ls-files'))
$forbiddenDir = '(?i)(^|/)(data|datasets|refweights|reference|worlds|relay-state|review-state|target|dist|release)(/|$)'
$forbiddenExt = '(?i)\.(pdb|log|jsonl|ndjson|zip|exe|dll|rlib|rmeta|bin|npz|safetensors|pt|ckpt|token|pem|key)$'
$fixturePaths = @(
    'apps/reviewer/tests/fixtures/recorder-export/take/000001.jsonl',
    'apps/reviewer/tests/fixtures/recorder-export/take/000002.jsonl'
)
$fixtureSet = @{}
foreach ($fixture in $fixturePaths) { $fixtureSet[$fixture] = $true }

$badTracked = @()
foreach ($path in $tracked) {
    if ($path -match $forbiddenDir) {
        $badTracked += $path
        continue
    }
    if (($path -match $forbiddenExt) -and (-not $fixtureSet.ContainsKey($path))) {
        $badTracked += $path
        continue
    }
    if (($path -match '(?i)(^|/)runs(/|$)') -and (-not $fixtureSet.ContainsKey($path))) {
        $badTracked += $path
    }
}
if ($badTracked.Count -gt 0) {
    Fail ("forbidden tracked files: " + (($badTracked | Select-Object -First 10) -join ', '))
}
$trackedSet = @{}
foreach ($path in $tracked) { $trackedSet[$path] = $true }
foreach ($fixture in $fixturePaths) {
    if (-not $trackedSet.ContainsKey($fixture)) {
        Fail "missing tracked fixture: $fixture"
    }
}
Write-Host "[hygiene] $($tracked.Count) tracked files are clean"

function Test-GitIgnored([string]$path) {
    & git -C $root check-ignore -q --no-index -- $path 2>$null
    return ($LASTEXITCODE -eq 0)
}

$mustIgnore = @(
    'datasets/example.jsonl', 'data/example.jsonl', 'refweights/example.bin',
    'runs/example.jsonl', 'worlds/example/world.mt',
    'apps/relay/relay-state/example.json', 'apps/reviewer/review-state/example.json',
    'release/example.zip', 'draft.zip', 'capture.jsonl', 'bundle.ndjson',
    'bundles/example.json', 'exports/example.zip', 'app.pdb', 'app.log',
    '.env', 'publish.token', 'observe-cred.json'
)
foreach ($path in $mustIgnore) {
    if (-not (Test-GitIgnored $path)) { Fail ".gitignore does not ignore $path" }
}
$mustKeep = @(
    'apps/reviewer/tests/fixtures/recorder-export/take/000001.jsonl',
    'apps/reviewer/tests/fixtures/recorder-export/take/000002.jsonl',
    'apps/relay/tests/fixtures/player-bridge-test/evidence-state.json',
    'apps/recorder/assets/DATA_GRANT.txt',
    'apps/recorder/licenses/THIRD-PARTY.txt'
)
foreach ($path in $mustKeep) {
    if (Test-GitIgnored $path) { Fail ".gitignore ignores needed file $path" }
}
Write-Host "[hygiene] ignore rules verified"
exit 0
