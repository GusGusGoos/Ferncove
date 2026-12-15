ferncove-relay server pack (example)
===================================

This folder is an example only.  Stage the actual pack with:

    .\scripts\stage-server-pack.ps1

It copies three source-only mods to dist/server-pack/mods/:

    miniagi_agent      (from apps/recorder/mods, canonical read-only source)
    miniagi_bridge     (from apps/recorder/mods, canonical read-only source)
    ferncove_observer   (from apps/relay/mods)

and writes VERSION.json and SHA256SUMS.txt.  No tokens, configs, worlds or
observation data are included.

Server setup outline
--------------------
1. Verify SHA256SUMS.txt after copying dist/server-pack/mods to the server.
2. Put miniagi_agent, miniagi_bridge and ferncove_observer into the world's
   world/worldmods/ directory (or the game's mods directory).
3. Copy server.conf.example to a private server.conf and edit:
     - bind_address / port
     - secure.http_mods = ferncove_observer
     - miniagi_bridge.player_mode = true
     - miniagi_bridge.player_name = <observed player>
     - ferncove_observer.relay_url = https://<relay-host>:8787
     - ferncove_observer.stream_id = st_...    (from `ferncove-relay stream create`)
     - ferncove_observer.players = <observed player>[,<other>]
     - ferncove_observer.publish_token_file = ferncove_observer_publish.token
4. Create world/ferncove_observer_publish.token containing ONLY the publish
   token for that stream (no trailing text).  Restrict filesystem permissions.
   Do not add ferncove_observer to secure.trusted_mods; secure.http_mods is what
   core.request_http_api() requires.  If the token file cannot be read by the
   sandboxed mod, the mod logs one warning and disables itself (the game keeps
   running).
5. Confirm the player account exists / is whitelisted on the server.  One
   observed player per bridge; use a dedicated AI account with consent.
6. The mod only POSTs observation batches outbound over HTTPS.  It never reads
   actions and no actions traverse the relay.

Notes
-----
- The server must reach the relay over HTTPS (port 8787 in the examples is
  just an example; use your TLS endpoint).  Outbound only; no inbound relay
  callback to the game server.
- The observer token is a publish-only credential.  If it leaks, revoke the
  stream (`ferncove-relay stream revoke --stream-id ...`) and create a new one.
- Never put tokens in URLs, configs shared with others, logs or screenshots.
- The Ferncove Recorder is local-only and must not include this mod or its token.
