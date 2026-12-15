# Ferncove Player

Standalone Win32 action injector for a stock Luanti client. It reads a JSONL
action file written by the AI host (for example a live model policy or a test
stream), injects keyboard/mouse transitions into one Luanti window, and releases
held controls if the action file goes stale (default 500 ms). It does not link
to an AI host and does not use the GPU.

```powershell
.\ferncove-player.exe --actions <path> [options]
.\ferncove-player.exe --actions <path> --process-name luanti.exe --focus
.\ferncove-player.exe --discover
```

See `ferncove-player.exe --help` for the full action-file schema (movement,
look deltas, buttons, slot, inventory/craft/chest/furnace UI actions), key
overrides and look-scale settings. The action file must be rewritten at least
every `--stale-ms` milliseconds even while holding a key.

For a local Luanti client, `scripts/start-bot-client.ps1` can start a stock
client and the injector together; pass `-Config` / `-LogFile` as needed, and
`-Luanti <path>` or set `FERNCOVE_LUANTI` if `luanti.exe` is not on `PATH`. On
Windows, run only one game input injector per interactive desktop for a given
account.

The detailed measured UI slot tables and historical test report are in
`REPORT.md`.
