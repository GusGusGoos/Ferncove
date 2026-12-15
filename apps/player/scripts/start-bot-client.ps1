<#
.SYNOPSIS
  Launch the stock Luanti client against a local server, print its HWND and
  optionally start ferncove-player.exe against it.

.DESCRIPTION
  Read-only with respect to the Luanti runtime and game tree. The client path
  comes from -Luanti, the FERNCOVE_LUANTI environment variable, or PATH.
  The client log goes to -LogFile and its config is -Config. Set path_user and
  path_cache in the config if the stock client must not write to the default
  Luanti user directory. Relative paths are resolved before children start.

.EXAMPLE
  .\start-bot-client.ps1 -Port 30144 -Config ..\runs\injector-test\client.conf `
      -LogFile ..\runs\injector-test\client.log -Actions ..\runs\injector-test\actions.jsonl `
      -InjectorLog ..\runs\injector-test\injector.log -Focus
#>
param(
    [int]$Port = 30144,
    [string]$Name = "bot",
    [string]$Luanti = "",
    [string]$Config = "",
    [string]$LogFile = "",
    [string]$InjectorPath = "",
    [string]$Actions = "",
    [string]$InjectorLog = "",
    [ValidateSet("post", "mouse")]
    [string]$ButtonMode = "mouse",
    [switch]$Focus,
    [switch]$NoInjector,
    [switch]$NoWaitInGame
)

$ErrorActionPreference = "Stop"

function Resolve-FullPath {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path)) { return $Path }
    return [System.IO.Path]::GetFullPath($Path)
}

$botRoot = Resolve-FullPath (Split-Path -Parent $PSScriptRoot)
$runDir = Join-Path $botRoot "runs"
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
$luanti = Resolve-FullPath $Luanti
if (-not (Test-Path -LiteralPath $luanti)) {
    throw "Luanti client not found: $luanti (pass -Luanti or set FERNCOVE_LUANTI)"
}
if ([string]::IsNullOrWhiteSpace($Config)) {
    $Config = Join-Path $PSScriptRoot "client.conf"
}
$Config = Resolve-FullPath $Config
if (-not (Test-Path -LiteralPath $Config)) {
    throw "Client config not found: $Config"
}
if ([string]::IsNullOrWhiteSpace($LogFile)) {
    $LogFile = Join-Path $runDir "client-$Port.log"
}
$LogFile = Resolve-FullPath $LogFile
if ([string]::IsNullOrWhiteSpace($InjectorPath)) {
    $releaseExe = Join-Path $botRoot "ferncove-player.exe"
    $devExe = Join-Path $botRoot "target\release\ferncove-player.exe"
    $InjectorPath = if (Test-Path -LiteralPath $releaseExe) { $releaseExe } else { $devExe }
}
$InjectorPath = Resolve-FullPath $InjectorPath
if (-not [string]::IsNullOrWhiteSpace($Actions)) {
    $Actions = Resolve-FullPath $Actions
}
if (-not [string]::IsNullOrWhiteSpace($InjectorLog)) {
    $InjectorLog = Resolve-FullPath $InjectorLog
}
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $LogFile) | Out-Null
New-Item -ItemType Directory -Force -Path $runDir | Out-Null

$argLine = "--go --address 127.0.0.1 --port $Port --name `"$Name`" " +
           "--config `"$Config`" --logfile `"$LogFile`""

Write-Host "starting stock client: $luanti"
Write-Host "  port=$Port name=$Name config=$Config"
Write-Host "  logfile=$LogFile"
$client = Start-Process -FilePath $luanti -ArgumentList $argLine `
    -WorkingDirectory $runDir -PassThru
Write-Host "  client pid=$($client.Id)"

function Find-ClientHwnd {
    param([int]$ProcessId, [int]$TimeoutSeconds = 60)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 250
        $p = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
        if (-not $p) { return $null }
        if ($p.MainWindowHandle -ne [IntPtr]::Zero) {
            return [int64]$p.MainWindowHandle
        }
    }
    return $null
}

$injector = $null
try {
    $hwnd = Find-ClientHwnd -ProcessId $client.Id -TimeoutSeconds 60
    if (-not $hwnd -and (Test-Path -LiteralPath $InjectorPath)) {
        # MainWindowHandle can be zero for SDL windows; ask the injector's
        # EnumWindows discovery instead.
        $line = & $InjectorPath --discover --pid $client.Id 2>$null
        if ($line -match "hwnd=(\d+)") {
            $hwnd = [int64]$Matches[1]
        }
    }
    if (-not $hwnd) {
        throw "client pid $($client.Id) did not expose a visible main window within 60 s"
    }
    Write-Host "  hwnd=$hwnd"

    # The window exists before the world/Media is ready. Injecting keys while the
    # client is still on the main menu can navigate menus, so wait until the title
    # reports [Multiplayer] before starting the injector or focusing.
    $title = ""
    if (-not $NoWaitInGame) {
        $deadline = (Get-Date).AddSeconds(90)
        $ready = $false
        while ((Get-Date) -lt $deadline) {
            $p = Get-Process -Id $client.Id -ErrorAction SilentlyContinue
            if (-not $p) { throw "client pid $($client.Id) exited while loading" }
            $p.Refresh()
            $title = $p.MainWindowTitle
            if ($title -and $title -match "\[Multiplayer\]") {
                $ready = $true
                Write-Host "  in-game: $title"
                break
            }
            Start-Sleep -Milliseconds 250
        }
        if (-not $ready) {
            if ($Focus -or $Actions) {
                throw "client did not enter multiplayer within 90 s (title: $title)"
            }
            Write-Warning "client still reports '$title' after 90 s"
        } else {
            # Let the first frame settle before asking for foreground.
            Start-Sleep -Milliseconds 1000
        }
    }

    if ($Focus) {
        if (-not ("BotClientFocus" -as [type])) {
            Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class BotClientFocus {
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
}
"@
        }
        $h = [IntPtr]$hwnd

        # WScript.Shell.AppActivate is the first choice, but on Windows 11 it can
        # return True without actually moving the foreground. A synthetic Alt tap
        # is the reliable fallback for the foreground lock; it is released before
        # any game keys are sent.
        $focused = $false
        for ($attempt = 0; $attempt -lt 30; $attempt++) {
            try {
                $ws = New-Object -ComObject WScript.Shell
                [void]$ws.AppActivate($client.Id)
            } catch {}
            if ([BotClientFocus]::GetForegroundWindow() -eq $h) {
                $focused = $true
                break
            }

            [BotClientFocus]::ShowWindow($h, 9) | Out-Null
            [BotClientFocus]::BringWindowToTop($h) | Out-Null
            [BotClientFocus]::SetForegroundWindow($h) | Out-Null
            if ([BotClientFocus]::GetForegroundWindow() -eq $h) {
                $focused = $true
                break
            }

            [BotClientFocus]::keybd_event(0x12, 0x38, 0, [UIntPtr]::Zero)
            try {
                Start-Sleep -Milliseconds 50
                [BotClientFocus]::SetForegroundWindow($h) | Out-Null
            } finally {
                # Always release Alt even if the script is interrupted.
                [BotClientFocus]::keybd_event(0x12, 0x38, 2, [UIntPtr]::Zero)
            }
            Start-Sleep -Milliseconds 250
            if ([BotClientFocus]::GetForegroundWindow() -eq $h) {
                $focused = $true
                break
            }
        }
        if (-not $focused) {
            throw "could not bring client hwnd=$hwnd to the foreground (Windows foreground lock)"
        }
        Write-Host "  focus: client is foreground"
    }

    if (-not $NoInjector -and -not [string]::IsNullOrWhiteSpace($Actions)) {
        if (-not (Test-Path -LiteralPath $InjectorPath)) {
            throw "Injector not found: $InjectorPath (build it with cargo build --release)"
        }
        if ([string]::IsNullOrWhiteSpace($InjectorLog)) {
            $InjectorLog = Join-Path $runDir "injector-$Port.log"
        }
        $injArgs = @(
            "--actions", $Actions,
            "--hwnd", "$hwnd",
            "--log", $InjectorLog,
            "--buttons", $ButtonMode
        )
        if ($Focus) { $injArgs += "--focus" }
        $injector = Start-Process -FilePath $InjectorPath -ArgumentList $injArgs `
            -WorkingDirectory (Split-Path -Parent $Actions) -PassThru -WindowStyle Hidden
        Write-Host "  injector pid=$($injector.Id) log=$InjectorLog"
    }
} catch {
    if ($injector) {
        Stop-Process -Id $injector.Id -Force -ErrorAction SilentlyContinue
    }
    Stop-Process -Id $client.Id -Force -ErrorAction SilentlyContinue
    throw
}

[pscustomobject]@{
    ClientPid   = $client.Id
    Hwnd        = $hwnd
    InjectorPid = if ($injector) { $injector.Id } else { $null }
    LogFile     = $LogFile
    InjectorLog = if ($injector) { $InjectorLog } else { $null }
}
