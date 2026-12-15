# Remote observation relay

Ferncove Relay lets an AI host watch a player on a remote Luanti server
without ever sending actions back. Data flow is one-way:

```text
Luanti server mod (ferncove_observer) --outbound HTTPS POST--> owner relay (ferncove-relay)
AI host observer (ferncove-relay observe) --long-poll HTTPS--> relay --> <run>/state.json
```

The relay is an optional remote-play tool and is separate from the local
Record -> Review -> Train loop described in [`ARCHITECTURE.md`](ARCHITECTURE.md)
and [`DATA.md`](DATA.md). It never creates or receives gameplay bundles/takes
and is not a dataset source; observation bodies are never persisted.

## Privacy, consent and security

- **Consent first.** Use a dedicated AI account for remote observation, and
  get permission from the Luanti server owner and players before observing
  them. Do not observe public servers or players who have not agreed.
- **Observation-only.** The observer mod publishes only observations (schema-2
  player state). It never reads `action.json`; the relay has no action
  endpoint. Player actions never traverse the relay.
- **Keep bodies in memory.** The relay keeps only the latest 8 batches or
  1 MiB per stream in memory; observation bodies are never persisted to disk.
  Logs contain only method, status, stream ID, bytes and duration.
- **The AI host writes state locally.** `observe` writes the latest validated
  observation snapshot to `<run>\state.json` atomically, or a minimal
  `player_connected:false` state on disconnect/stale/invalid data. That local
  state is for the AI host/Player; it is not uploaded to the relay or anywhere
  else.
- **Tokens and TLS.** Stream creation prints the publish and join tokens once;
  only SHA-256 token hashes are stored in `--state-dir`. Join tokens are
  single-use and expire after 15 minutes. Non-loopback binds require `--cert`
  and `--key`; `--loopback-http` is only an explicit opt-in for an isolated
  tunnel/reverse-proxy development setup. The observer mod refuses a non-HTTPS
  `relay_url`.
- **Only outbound-network pieces.** Relay is the only component with outbound
  HTTPS clients: the observer mod POSTs observations to the configured relay,
  and the AI host's `join`/`observe` commands long-poll that relay. No gameplay
  dataset is downloaded or uploaded; see [`DATASETS.md`](DATASETS.md).

## Owner: run the relay server

```powershell
# Loopback development mode (plain HTTP allowed on 127.0.0.1/::1):
.\ferncove-relay.exe serve --bind 127.0.0.1:8787 --state-dir relay-state

# Public bind: TLS is mandatory.
.\ferncove-relay.exe serve --bind 0.0.0.0:8787 `
  --state-dir C:\relay-state --cert fullchain.pem --key privkey.pem
```

Non-loopback binds without `--cert`/`--key` refuse to start. `--loopback-http`
explicitly opts into plaintext for an isolated tunnel/reverse-proxy dev setup.
`--state-dir` holds hashed credentials, stream metadata and session tombstones,
never observation bodies. Use the same `--state-dir` for `stream` commands.
The relay has no user-account system or admin web UI; protect the TLS key, token
files and state directory with appropriate file permissions.

TLS runbook:

1. Give the relay a DNS name (for example `relay.example.com`) and open its
   port (e.g. 8787/tcp), or put it behind a TLS-terminating reverse proxy.
2. Obtain a certificate chain and private key from a public CA (for example
   Let's Encrypt) or your CA; restrict key access to the relay service account.
3. Start with `--cert`/`--key`; verify
   `curl -sS https://relay.example.com:8787/v1/health` returns
   `{"ok":true,"v":1,"service":"ferncove-relay",...}` with `Cache-Control:
   no-store`.
4. Back up `--state-dir` if streams/revocations must survive a host rebuild.
   Restarting clears the in-memory observation ring (observers see gaps or
   heartbeats, never old-session data).
5. Revoke a leaked stream immediately:
   `ferncove-relay.exe stream revoke --stream-id st_... --state-dir ...`.

## Pairing a stream

Stream creation prints the publish and join tokens once; only SHA-256 hashes are
stored. Save tokens to private files (never commit them or place them in the
repository), for example `publish.token` (for the game server) and `join.token`
(for the AI host). Join tokens are single-use and expire after 15 minutes.

```powershell
# 1. Create a stream
.\ferncove-relay.exe stream create --label "alice-luanti" --player ai_observer --state-dir relay-state
# Lists metadata only (no tokens):
.\ferncove-relay.exe stream list --state-dir relay-state

# 2. AI host exchanges the join token once for an observe credential
.\ferncove-relay.exe join --relay https://relay.example.com:8787 `
  --stream-id st_... --token-file join.token --cred-out observe-cred.json

# 3. AI host mirrors observations into <run>/state.json
.\ferncove-relay.exe observe --relay https://relay.example.com:8787 `
  --stream-id st_... --cred observe-cred.json --state-out <run>\state.json
```

`join`/`observe` verify the relay TLS certificate using the platform trust
store. `observe --once` fetches a single current snapshot and exits.

## Server mod pack

Stage the server pack locally (from `apps/relay`):

```powershell
.\scripts\stage-server-pack.ps1
```

This copies `apps/recorder/mods/miniagi_agent`, `apps/recorder/mods/miniagi_bridge`
and `apps/relay/mods/ferncove_observer` into `apps/relay/dist/server-pack/`,
writes `VERSION.json` and `SHA256SUMS.txt`, and copies no tokens, worlds or
observations. Put those three mods into the world's `worldmods/` directory (or
global `mods/`) and configure:

```ini
secure.http_mods = ferncove_observer
secure.trusted_mods = miniagi_bridge, miniagi_agent
miniagi_bridge.player_mode = true
miniagi_bridge.player_name = ai_observer
ferncove_observer.enabled = true
ferncove_observer.relay_url = https://relay.example.com:8787
ferncove_observer.stream_id = st_...
ferncove_observer.players = ai_observer
ferncove_observer.publish_token_file = ferncove_observer_publish.token
ferncove_observer.batch_interval = 0.15
```

Create `world/ferncove_observer_publish.token` containing ONLY the publish
token. Do **not** add `ferncove_observer` to `secure.trusted_mods`;
`secure.http_mods` is what permits its outbound HTTPS request, not full trusted
Lua access. See `apps/relay/server-pack.example/` for a full example.

## AI host client (stock Luanti)

Launch one stock Luanti client for the dedicated AI account using
`apps/relay/scripts/start-remote-client.ps1` with a password file (the password
never appears on argv). Pass `-Luanti <path>` or set `FERNCOVE_LUANTI` if
`luanti.exe` is not on `PATH`. If a separate client machine needs the action
injector, pair it with `ferncove-player.exe`; the observer itself never injects
actions. Keep password/token/credential files private and out of git.

## Verification status

Loopback end-to-end tests pass (`cargo test --release -- --test-threads=1` in
`apps/relay`). A manual loopback vertical slice with the built
`ferncove-relay.exe` (`serve` -> `stream create` -> `join` -> `publish` ->
`observe --once`) also passed: `/v1/health` reported service `ferncove-relay`,
`stream list` and server logs did not expose tokens, and the mirrored
`state.json` was semantically identical to the published schema-2 fixture. The
observer mod's Lua API calls were checked against the pinned Luanti
`lua_api.md`, but the observer mod and TLS handshake have not been run live
against a Luanti server / public CA certificate in the local build environment.
Test the loopback vertical slice and a small real server with consent before
relying on it publicly.
