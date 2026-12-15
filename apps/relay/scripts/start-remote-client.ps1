<#
.SYNOPSIS
  Launch one stock Luanti client against a remote server using a password file.

.DESCRIPTION
  Wrapper/example for a stock Luanti client on an interactive desktop.
  The account password is never placed on the command line: the stock client
  reads it from -PasswordFile via its --password-file option.  The password
  file contents are never read, printed or logged by this script.

  Run only ONE stock client per interactive desktop for a dedicated AI account.
  The client executable defaults to the same stock build used by
  apps/player/scripts/start-bot-client.ps1.  This script does not start an
  injector and does not contact the relay.

.EXAMPLE
  .\scripts\start-remote-client.ps1 -Address 203.0.113.10 -Port 30000 `
      -Name ai_observer -PasswordFile C:\secrets\ai_observer.pw `
      -LogFile C:\runs\ai_observer-client.log
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Address,
    [int]$Port = 30000,
    [string]$Name = "ai_observer",
    [Parameter(Mandatory = $true)]
    [string]$PasswordFile,
    [string]$Luanti = "",
    [string]$Config = "",
    [string]$LogFile = ""
)

$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($Address)) {
    throw "-Address must not be empty"
}
if ([string]::IsNullOrWhiteSpace($Name)) {
    throw "-Name must not be empty"
}
if ($Port -lt 1 -or $Port -gt 65535) {
    throw "-Port must be 1..65535"
}
if (-not (Test-Path -LiteralPath $PasswordFile -PathType Leaf)) {
    throw "Password file not found: $PasswordFile"
}
$pwInfo = Get-Item -LiteralPath $PasswordFile
if ($pwInfo.Length -le 0) {
    throw "Password file is empty: $PasswordFile"
}
$PasswordFile = $pwInfo.FullName

$relayRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($Luanti) -and -not [string]::IsNullOrWhiteSpace($env:FERNCOVE_LUANTI)) {
    $Luanti = $env:FERNCOVE_LUANTI
}
if ([string]::IsNullOrWhiteSpace($Luanti)) {
    $cmd = Get-Command luanti.exe -ErrorAction SilentlyContinue
    if ($cmd) { $Luanti = $cmd.Source }
}
if ([string]::IsNullOrWhiteSpace($Luanti)) {
    throw "Luanti client not found: pass -Luanti <path> or set FERNCOVE_LUANTI"
}
if (-not (Test-Path -LiteralPath $Luanti)) {
    throw "Luanti client not found: $Luanti (pass -Luanti or set FERNCOVE_LUANTI)"
}
if ([string]::IsNullOrWhiteSpace($LogFile)) {
    $runDir = Join-Path $relayRoot "runs\client"
    New-Item -ItemType Directory -Force -Path $runDir | Out-Null
    $LogFile = Join-Path $runDir ("client-{0}-{1}.log" -f ($Name -replace '[^A-Za-z0-9_.-]', '_'), $Port)
} else {
    $runDir = Split-Path -Parent $LogFile
    if ([string]::IsNullOrWhiteSpace($runDir)) { $runDir = (Get-Location).Path }
    New-Item -ItemType Directory -Force -Path $runDir | Out-Null
    $LogFile = [System.IO.Path]::GetFullPath($LogFile)
}

# Build an argument list. Only the password FILE PATH is passed on argv.
$clientArgs = @(
    "--go",
    "--address", $Address,
    "--port", "$Port",
    "--name", $Name,
    "--password-file", $PasswordFile,
    "--logfile", $LogFile
)
if (-not [string]::IsNullOrWhiteSpace($Config)) {
    if (-not (Test-Path -LiteralPath $Config)) {
        throw "Client config not found: $Config"
    }
    $Config = [System.IO.Path]::GetFullPath($Config)
    $clientArgs += @("--config", $Config)
}

Write-Host "starting stock Luanti client: $Luanti"
Write-Host "  address=$Address port=$Port name=$Name password_file=$PasswordFile"
Write-Host "  logfile=$LogFile"

$client = Start-Process -FilePath $Luanti -ArgumentList $clientArgs `
    -WorkingDirectory $runDir -PassThru
Write-Host "  client pid=$($client.Id)"

[pscustomobject]@{
    ClientPid    = $client.Id
    Address      = $Address
    Port         = $Port
    Name         = $Name
    PasswordFile = $PasswordFile
    LogFile      = $LogFile
}
