# ferncove-relay — observation-only remote relay (MVP)

`apps/relay/` is a self-contained MVP for watching a dedicated Luanti
player from an AI host across the network.  It is **observation-only**:

```
Luanti server mod (ferncove_observer)  --outbound HTTPS POST-->  owner-run relay (ferncove-relay)  <--long-poll HTTPS--  AI host observer (ferncove-relay observe)  -->  <run>/state.json
```

- Actions **never** traverse the relay.  The server mod never reads
  `action.json` and there is no action endpoint.
- Only observations flow one way.  The relay keeps the latest **8 batches or
  1 MiB per stream** in memory; observation bodies are never persisted to disk.
- The AI host mirrors the latest validated schema-2 `PlayerState` to
  `<run>/state.json` (raw observation JSON, atomically replaced), or writes a
  minimal `player_connected:false` state when the relay is lost, stale
  (`--stale-ms`) or delivering invalid data.

No GPU is required for the relay, observer mod or stock-client helper. The
Ferncove Recorder remains local-only and must not include the observer mod or
relay credentials.

## Layout

```
apps/relay/
├── Cargo.toml, Cargo.lock
├── src/
│   ├── main.rs        CLI: serve, stream create/list/revoke, join, observe, publish (dev helper)
│   ├── lib.rs
│   ├── auth.rs        tokens, SHA-256 hashing, constant-time compare, publish token bucket
│   ├── protocol.rs    envelope v1, heartbeat, join payloads, zlib caps
│   ├── validate.rs    untrusted schema-2 PlayerState validator + disconnected state
│   ├── store.rs       persistent hashed auth/session metadata, atomic writes
│   ├── server.rs      joins, replay protection, session tombstones, memory ring, long-poll
│   ├── http.rs        blocking HTTP/1.1 parser/writer, routing, TLS (rustls+ring), logs
│   ├── client.rs      join + observe loop, stale/disconnect handling, credential files
│   └── error.rs
├── tests/relay_e2e.rs end-to-end server/observer/validator tests
├── mods/ferncove_observer/{mod.conf,init.lua}
├── server-pack.example/{server.conf.example,README.txt}
├── scripts/stage-server-pack.ps1
├── scripts/start-remote-client.ps1
└── README.md
```

## Build and test

From `apps/relay/`:

```powershell
cargo build --release
cargo test --release -- --test-threads=1
```

The binary is `target\release\ferncove-relay.exe`.  The tests use loopback HTTP
only (no GPU, no live Luanti).

## Relay server (owner)

```powershell
# Loopback development mode (plain HTTP is allowed on 127.0.0.1/::1 by default):
.\target\release\ferncove-relay.exe serve --bind 127.0.0.1:8787 --state-dir relay-state

# Production / public bind: TLS is mandatory (cert and key required):
.\target\release\ferncove-relay.exe serve --bind 0.0.0.0:8787 `
    --state-dir C:\relay-state --cert C:\relay\tls\fullchain.pem --key C:\relay\tls\privkey.pem
```

- `--state-dir` defaults to `./relay-state` for both `serve` and `stream`
  commands.  Use the same `--state-dir` for stream administration and serving.
- `--cert FILE --key FILE`: PEM certificate chain (`CERTIFICATE` blocks, server
  cert first, intermediates after) and private key (`PRIVATE KEY` PKCS#8,
  `RSA PRIVATE KEY` PKCS#1, or `EC PRIVATE KEY` SEC1).  Both must be given
  together.  `rustls` uses the `ring` provider; TLS 1.2/1.3, HTTP/1.1 only.
- **TLS policy:** a non-loopback bind (`0.0.0.0`, a LAN/public IP, etc.)
  **refuses to start** without `--cert`/`--key`.  `--loopback-http` explicitly
  opts into plaintext even on a non-loopback bind; it is intended only for an
  isolated tunnel/reverse-proxy dev setup and is rejected when combined with
  `--cert`/`--key`.  Never expose plaintext bearer tokens on an untrusted
  network.
- Paths: `GET /v1/health` (no stream data), `POST /v1/join`,
  `POST /v1/streams/{id}/batch`, `GET /v1/streams/{id}/observations`.
- Logs go to stdout, one line per request, **only**
  `relay method=... status=... stream_id=... bytes=... duration_ms=...`.
  Query strings, tokens, Authorization headers, bodies, player names and
  labels are never logged.  Use `--no-learn` when testing prompts against the
  workbench observer mirror; live learning is unrelated to this relay.

### TLS runbook

1. Give the relay a DNS name (e.g. `relay.example.com`) and open only the
   relay port (e.g. 8787/tcp, or put it behind a TLS-terminating reverse proxy
   that forwards to `127.0.0.1:8787`).
2. Obtain a certificate chain with a public CA (for example Let's Encrypt via
   certbot/acme.sh) or your organisation's CA.  Keep the private key readable
   only by the relay service account.
3. Start the relay with `--cert fullchain.pem --key privkey.pem` and verify:
   `curl -sS https://relay.example.com:8787/v1/health` returns
   `{"ok":true,"v":1,"service":"ferncove-relay","now":...}` with
   `Cache-Control: no-store`.
4. Restrict `--state-dir` to the relay account (it holds hashed credentials,
   labels/player names, session ids/high-water/tombstones and ring metadata —
   never observation bodies).  Back it up if you need streams/revocations to
   survive a host rebuild; restarting the relay clears the in-memory ring
   (observers see gaps/heartbeats, never old-session data).
5. Rotate certificates by restarting the relay with the new PEM files; stream
   state in `--state-dir` persists across restarts.
6. Revoke a stream immediately if a token leaks:
   `.\target\release\ferncove-relay.exe stream revoke --stream-id st_... --state-dir ...`.
   Revoked streams return `403` for publish, observe and join.

## Pairing flow

Stream creation prints the publish and join tokens **once**; only SHA-256
hashes are stored in `state.json`.

```powershell
# 1. Owner creates a stream (save publish_token and join_token now):
.\target\release\ferncove-relay.exe stream create --label "alice-luanti" --player ai_observer --state-dir relay-state
# Outputs JSON: stream_id, label, player, publish_token, join_token, join_expires_at, created_at

.\target\release\ferncove-relay.exe stream list --state-dir relay-state     # metadata only, no tokens/hashes
```

Write the tokens to separate private files, e.g. `publish.token` (for the
game server) and `join.token` (for the AI host).  The join token is single-use
and expires after 15 minutes (`DEFAULT_JOIN_TTL_SECS = 900`).

```powershell
# 2. AI host exchanges the join token once for a subscribe credential file:
.\target\release\ferncove-relay.exe join --relay https://relay.example.com:8787 `
    --stream-id st_... --token-file join.token --cred-out observe-cred.json

# 3. AI host runs the observer mirror:
.\target\release\ferncove-relay.exe observe --relay https://relay.example.com:8787 `
    --stream-id st_... --cred observe-cred.json `
    --state-out C:\runs\player-remote\state.json `
    --wait-ms 15000 --stale-ms 10000
    # add --once to poll once, write state.json and exit (0 = valid snapshot mirrored, 1 = disconnected written)
```

- `join` refuses plain `http://` relay URLs except loopback hosts
  (`localhost`, `127.0.0.1`, `::1`) for local dev.  It never prints tokens.
  The credential file is written atomically (mode 0600 on Unix); protect it.
- `observe` validates every envelope and every snapshot as untrusted schema-2
  `PlayerState`.  On valid data it writes the latest snapshot's **raw `obs`
  JSON bytes verbatim** to `--state-out` (atomic replace).  On relay
  loss/unreachable, no valid snapshot for `--stale-ms`, or invalid data it
  writes the minimal schema-2 disconnected state
  `{"schema":2,"obs_version":2,"mode":"player","player_name":"...","player_connected":false,"tick":...,"errors":[]}`
  and never writes tokens, relay URLs or transport metadata to `state.json`.
- It reconnects with exponential backoff (0.2 s → cap 10 s), resets its cursor
  on session change, treats `X-Ferncove-Gap` / missing sequence ranges as lost
  history (logs a numeric gap, mirrors the latest snapshot in the batch,
  never attempts history replay), and starts at `--wait-ms` capped by the
  remaining stale time so it can write the disconnected state on time even
  while long-polling.  `--wait-ms` must be `<= 20000` (server maximum long-poll
  is 20 s; default 15000); continuous mode also requires `--wait-ms > 0`
  (`--wait-ms 0` is allowed only with `--once`).  `--stale-ms` must be `> 0`
  (default 10000).  The observer client does not follow HTTP redirects, so a
  bearer token is never forwarded to a redirected origin.
- `observe` logs only short status/gap/error lines to stderr; no token, body
  or full observation is logged.

## Server pack and Luanti server setup

Stage the server pack (source-only mods + `VERSION.json` + `SHA256SUMS.txt`):

```powershell
.\scripts\stage-server-pack.ps1
# writes apps/relay/dist/server-pack/mods/{miniagi_agent,miniagi_bridge,ferncove_observer}
# plus VERSION.json and SHA256SUMS.txt (no tokens, configs, worlds or data)
```

Copy `dist/server-pack/mods/*` to the Luanti server world's `worldmods/` (or
the game's mods dir).  `ferncove_observer` depends on `miniagi_bridge` and only
reads `world/miniagi_bridge/state.json` (player mode, schema 2).

`ferncove_observer` settings (`minetest.conf` / `server.conf`):

| Setting | Meaning |
| --- | --- |
| `ferncove_observer.enabled` | `true` to enable publishing (default `false`) |
| `ferncove_observer.relay_url` | `https://relay.example.com:8787` (must start with `https://`; the mod refuses non-HTTPS) |
| `ferncove_observer.stream_id` | `st_...` from `stream create` |
| `ferncove_observer.players` | comma-separated allowlist; snapshots whose `player_name` is not listed are ignored |
| `ferncove_observer.publish_token_file` | path to a file containing only the publish token. Relative paths resolve against the world directory. Because the observer is a normal sandboxed mod, the token file must be inside the world directory (outside `worldmods/`/game; e.g. `world/ferncove_observer_publish.token`) unless you deliberately grant trusted-mod access. Default `ferncove_observer_publish.token`. |
| `ferncove_observer.batch_interval` | optional seconds before a partial batch is flushed (default 0.15, clamped 0.05..1.0) |

Required server config lines (see `server-pack.example/server.conf.example`):

```ini
secure.http_mods = ferncove_observer
secure.trusted_mods = miniagi_bridge, miniagi_agent
miniagi_bridge.player_mode = true
miniagi_bridge.player_name = ai_observer
ferncove_observer.enabled = true
ferncove_observer.relay_url = https://relay.example.com:8787
ferncove_observer.stream_id = st_REPLACE_ME
ferncove_observer.players = ai_observer
ferncove_observer.publish_token_file = ferncove_observer_publish.token
```

- The mod calls `core.request_http_api()` once at load from main scope.  It
  requires `secure.http_mods = ferncove_observer` (or an admin allowlisting the
  mod in `secure.http_mods`); it does **not** require `secure.trusted_mods`.
  `miniagi_bridge`/`miniagi_agent` keep whatever trusted-mod access they
  already require.
- If the HTTP API is unavailable, or config/token is invalid, the mod logs one
  warning and disables itself; it never fails the game.
- It reads state at 20 Hz, queues raw snapshot JSON (max 8, drop-oldest),
  coalesces disconnected frames to about 1/s, deduplicates unchanged connected
  frames, assigns consecutive sequence numbers, and flushes when 8 are queued
  or the oldest has waited `batch_interval`.
- It compresses the envelope with `core.compress(envelope, "deflate", 6)`
  (zlib-wrapped deflate, level 6), keeps at most one HTTP request in flight,
  self-clocks from the globalstep, uses `timeout = 5`, `quiet = true`,
  `extra_headers` as an array of `"Header: value"` strings with
  `Authorization: Bearer <publish_token>` (never in the URL), and backs off
  exponentially with jitter capped at 5 s on failure.  Oversized batches
  (>64 KiB compressed) are dropped and counted, never sent.
- Failed/timeout/409 batches are dropped (their snapshots are counted in the
  next successful envelope's `dropped` field); sequence gaps are legal and the
  relay reports them via `X-Ferncove-Gap`.
- A new `session_id` is generated at mod load (`obs_<hex>_<hex>`).  Restarting
  the world/mod starts a new session; the relay retires the previous session
  as a tombstone and rejects late batches from it with `409 session_retired`.
- The mod never reads action files and cannot inject actions.

### Stock client for the observed player

Use `scripts/start-remote-client.ps1` on the interactive desktop that runs the
stock Luanti client for the dedicated AI account.  It uses the same stock
client layout as `apps/player/scripts/start-bot-client.ps1` and passes
`--go --address --port --name --password-file` (plus `--logfile`/`--config`).
Pass `-Luanti <path>` or set `FERNCOVE_LUANTI` if `luanti.exe` is not on `PATH`.
The password is **never** placed on argv; the client reads the contents of
`-PasswordFile` itself.  The script never reads or prints the password.

```powershell
.\scripts\start-remote-client.ps1 -Address 203.0.113.10 -Port 30000 `
    -Name ai_observer -PasswordFile C:\secrets\ai_observer.pw `
    -LogFile C:\runs\ai_observer-client.log
```

Run **one stock client per interactive desktop** for a dedicated AI account.
Do not run multiple stock clients in one desktop session (window focus/input
is shared).  One observed player per `miniagi_bridge`; use a dedicated AI
account with consent and server-owner permission, and never reuse a human
player's password or session.

## Consent, privacy and secret handling

- Only observe players/servers where the owner and the observed account's
  operator consent.  Use dedicated AI accounts (never a human's account or
  shared admin credentials).  Register/whitelist the AI account with the
  server; keep the password in a private file, never in argv, configs, logs or
  chat.
- `ferncove_observer` sends raw `PlayerState` observations from
  `miniagi_bridge/state.json` (position, inventory, nearby voxels/view,
  player name, etc.) to your relay.  Treat the relay host and state directory
  as sensitive; observation bodies stay in relay RAM only, but the AI host's
  `state.json` and the game server's bridge state file contain observations.
- Tokens are shown only once at `stream create`/`join`.  Store them in files
  readable only by the relevant process, never in URLs, never in shell
  history/logs.  The relay persists only SHA-256 hashes, roles, stream ids,
  expiry/used flags, current session/high-water, retired-session tombstones
  and ring counters; observation bodies are not written to disk or logged.
- Ferncove Recorder remains **local-only**: do not include
  `ferncove_observer` or relay credentials in Recorder profiles/server packs,
  and do not point the Recorder at the remote relay.
- The relay HTTP service has no user-facing UI or admin authentication; its
  only public surface is the bearer-token API above.  Bind it behind TLS.

## Protocol v1 summary

- **Auth:** `Authorization: Bearer <token>`; tokens are 32 random bytes
  (base64url, 256 bits) with prefixes `mgp_` (publish), `mgj_` (one-time join),
  `mgs_` (subscribe).  Strict role separation: publish cannot read, subscribe
  cannot publish, join cannot publish/read directly.  Stream ids are opaque
  `st_` + 128 random bits.  Hash comparison is constant-time.
- **`POST /v1/join`** body `{v:1, stream_id, agent_id, client_nonce}` with the
  join token; returns `{v:1, stream_id, subscribe_token, role:"subscribe",
  obs_schema:2, obs_version:2}`, `Cache-Control: no-store`.  Single use,
  15-minute TTL, revoked/used/expired/role mismatches rejected.
- **`POST /v1/streams/{id}/batch`** with publish token: zlib-wrapped deflate
  envelope JSON.  Envelope:
  `{v:1,type:"batch",stream_id,session_id,obs_schema:2,obs_version:2,first_seq,last_seq,dropped?,snapshots:[{seq,obs}]}`
  with 1..=8 contiguous sequence snapshots (first_seq >= 1) where every `obs`
  is a valid schema-2 PlayerState whose `player_name` equals the stream's
  configured player.  Replay rules: same session requires `first_seq >
  high_water` (duplicates/overlaps/old/reordered → `409`); a new session id
  not in the retired tombstones becomes current, resets high-water and clears
  the ring; a tombstoned session is `409 session_retired`.  Sequence gaps
  between accepted batches are allowed and reported to observers.
- **`GET /v1/streams/{id}/observations?after=<seq>&session=<sid>&wait_ms=<ms>`**
  with subscribe token.  Long-poll up to `wait_ms` (default 15000, max 20000).
  Returns the next retained batch after the cursor as zlib deflate JSON
  (`Content-Type: application/vnd.ferncove.envelope+json`,
  `X-Ferncove-Encoding: deflate`) or a plain JSON heartbeat
  `{v:1,type:"heartbeat",stream_id,session_id,high_water,ts}`
  (`Content-Type: application/json`).  `X-Ferncove-Gap: N` is set when the
  returned batch's `first_seq` is more than `cursor+1` (oldest ring batches
  were dropped or history was lost).  `X-Ferncove-Session-Changed: 1` is set
  when the cursor's session differs from the current session (the response is
  the new session's earliest retained batch, or a heartbeat if none yet).
  All authenticated responses carry `Cache-Control: no-store`.
- **Caps:** header block 16 KiB / 64 headers, request target 2 KiB, POST
  `Content-Length` body <=64 KiB (only Content-Length; chunked rejected),
  compressed batch <=64 KiB, decompressed envelope <=256 KiB enforced with a
  streaming `take(limit+1)` decoder (no decompression bombs), <=8 snapshots.
  JSON limits: depth <=24 (serde recursion limit 128 also blocks deeper),
  string <=1024 bytes, array <=8192, object keys <=128, nodes <=100000, finite
  numbers only.  PlayerState checks: schema 2/obs_version 2/mode "player",
  `player_connected` bool, full inventory/stack/target/controls/flags bounds,
  `view` 48x27/rle2_v1 RLE sum/codes/distances/centre/entities <=256,
  `view.tick <= tick`, `view_tick`==`view.tick`, `vox16` dim 1..=64, RLE sums
  `dim^3`, id/count bounds, `vox16.tick <= tick`, `vox16_tick <= tick`.
  Publish rate limit ~25 req/s with burst 50 per stream (`429`).  IO timeouts
  5 s on read/write/header/body; max 256 concurrent connections (excess
  dropped).  Malformed input returns 4xx JSON `{"ok":false,"error":"..."}`.
- **Errors:** `400` malformed envelope/obs/query/JSON, `401` missing/bad token
  or wrong role, `403` revoked / join used / join expired, `404` unknown
  stream/route (or invalid stream id), `405` wrong method, `409` replay /
  out-of-order / session retired, `411` POST without Content-Length, `413`
  body/envelope too large, `417` unsupported Expect, `429` rate limited,
  `431` headers too large, `408` request timeout, `500` internal/persistence
  error.

### Dev helper `publish`

For loopback/manual testing only (the Luanti mod speaks HTTPS itself):

```powershell
.\target\release\ferncove-relay.exe publish --relay http://127.0.0.1:8787 `
    --stream-id st_... --session-id dev-1 --first-seq 1 `
    --publish-token-file publish.token --state-file state.json
```

It wraps one valid schema-2 state document in an envelope and POSTs it.

## Notes and MVP limitations

- The relay is a single process with in-memory rings and rate-limit buckets;
  no HA, no clustering, no rate limit across restarts.  Ring bytes are counted
  on the decompressed envelope; a single accepted batch is <=256 KiB so at
  least one batch always fits in the 1 MiB ring.
- Restarting the relay loses retained observation batches (by design they are
  never persisted); stream auth, sessions, high-water, tombstones and ring
  counters persist.  Observers re-sync via gaps/heartbeats.
- State files are protected by filesystem permissions/atomic rename and a
  short-lived `state.json`-directory `.state.lock` file that serializes
  read-modify-write mutations across the relay and `stream create`/`revoke`
  CLI processes (stale locks from a crashed process are reclaimed after ~10 s).
  They are not encrypted at rest; the host OS/account is in the trust boundary.
- The relay accepts only `Content-Length` bodies (no chunked upload); the
  observer client and mod both send `Content-Length`.
- The mod token file must be readable by the sandboxed mod; if it is outside
  the world directory, the mod disables itself with a warning unless an admin
  chooses to grant trusted-mod access (not required for normal use).
- `observe` treats any invalid envelope/snapshot as a protocol failure and
  writes the minimal disconnected state; it does not attempt to repair or
  partially apply an invalid batch.
- No live Luanti server/stock client/GPU run was performed for this MVP; the
  automated suite covers the protocol and loopback end-to-end flows only.
