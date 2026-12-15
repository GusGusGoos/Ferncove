-- ferncove_observer: observation-only outbound relay publisher.
--
-- Reads world/miniagi_bridge/state.json (schema 2, mode "player"), queues raw
-- snapshots (max 8, drop-oldest), zlib-compresses an envelope v1 batch with
-- core.compress(..., "deflate", 6), and POSTs it over HTTPS with the publish
-- token in the Authorization header.  It never reads actions, never runs an
-- action path, and never logs tokens or observation bodies.
--
-- Requires `secure.http_mods = ferncove_observer` (NOT trusted_mods).  The
-- token file is read with io.open as an ordinary sandboxed mod, so keep it
-- inside the world directory (relative paths are resolved against the world
-- path), e.g. world/ferncove_observer_publish.token.

local MOD = "ferncove_observer"
local GLOBALSTEP_INTERVAL = 0.05
local MAX_PENDING = 8
local MAX_STATE_BYTES = 262144
local MAX_WIRE_BYTES = 65536
local HTTP_TIMEOUT = 5
local BACKOFF_MAX = 5.0
local DISCONNECTED_INTERVAL = 1.0
local DEFAULT_BATCH_INTERVAL = 0.15

local function warn_once(msg)
    core.log("warning", MOD .. ": " .. msg .. " (mod disabled)")
end

local function read_setting_bool(key, default)
    local ok, value = pcall(function() return core.settings:get_bool(key, default) end)
    if ok then return value == true end
    return default
end

local function read_setting_string(key, default)
    local ok, value = pcall(function() return core.settings:get(key) end)
    if ok and type(value) == "string" then return value end
    return default
end

if not read_setting_bool("ferncove_observer.enabled", false) then
    return
end

-- Must be requested once at mod load time from main scope.
local http_api = core.request_http_api()
if not http_api then
    warn_once("HTTP API unavailable; add ferncove_observer to secure.http_mods")
    return
end

math.randomseed(core.get_us_time() % 2147483647)

local function trim(s)
    return (s:match("^%s*(.-)%s*$"))
end

local relay_url = trim(read_setting_string("ferncove_observer.relay_url", ""))
relay_url = relay_url:gsub("/+$", "")
if relay_url == "" or not relay_url:match("^https://[%w%.%-]+") then
    warn_once("ferncove_observer.relay_url must be an https:// URL")
    return
end
if relay_url:find("[%s%?%#]") then
    warn_once("ferncove_observer.relay_url must not contain whitespace, query or fragment")
    return
end

local stream_id = trim(read_setting_string("ferncove_observer.stream_id", ""))
if stream_id == "" or #stream_id > 128 or not stream_id:match("^[%w_%-]+$") then
    warn_once("ferncove_observer.stream_id is missing or invalid")
    return
end

local players_csv = read_setting_string("ferncove_observer.players", "")
local allowed_players = {}
local allowed_count = 0
for name in players_csv:gmatch("[^,]+") do
    name = trim(name)
    if name ~= "" then
        allowed_players[name] = true
        allowed_count = allowed_count + 1
    end
end
if allowed_count == 0 then
    warn_once("ferncove_observer.players allowlist is empty")
    return
end

local world_path = core.get_worldpath()
local token_file = trim(read_setting_string(
    "ferncove_observer.publish_token_file", MOD .. "_publish.token"))
if token_file == "" then
    token_file = MOD .. "_publish.token"
end
local function resolve_world_path(p)
    if p:match("^%a:[/\\]") or p:sub(1, 1) == "/" or p:sub(1, 1) == "\\" then
        return p
    end
    return world_path .. "/" .. p
end
local token_path = resolve_world_path(token_file)
local token_ok, token_text = pcall(function()
    local f = io.open(token_path, "rb")
    if not f then return nil end
    local text = f:read(1024)
    f:close()
    return text
end)
local publish_token = token_ok and type(token_text) == "string" and trim(token_text) or ""
if publish_token == ""
        or #publish_token < 16 or #publish_token > 256
        or not publish_token:match("^[%w_%-]+$") then
    warn_once("publish token file is missing or malformed")
    return
end

local batch_interval = DEFAULT_BATCH_INTERVAL
do
    local raw_interval = tonumber(read_setting_string("ferncove_observer.batch_interval", ""))
    if raw_interval and raw_interval > 0 then
        batch_interval = math.max(0.05, math.min(1.0, raw_interval))
    end
end

local STATE_PATH = world_path .. "/miniagi_bridge/state.json"
local BATCH_URL = relay_url .. "/v1/streams/" .. stream_id .. "/batch"
local SESSION_ID = string.format(
    "obs_%x_%x",
    core.get_us_time() % 0x7fffffff,
    math.random(0, 0x7fffffff))

local function now_s()
    return core.get_us_time() / 1000000
end

-- Queue and batching state.
local pending = {}          -- array of { seq = n, raw = "<json>", t = seconds }
local next_seq = 1
local lost_count = 0        -- dropped snapshots not yet reported in a delivered envelope
local in_flight = nil       -- { count = n, dropped = n }
local next_send_at = 0
local failures = 0
local last_disconnected_at = -1000
local last_enqueued_raw = nil
local last_enqueued_connected = nil
local last_warn_at = -1000
local tick_accum = 0

local function runtime_warn(msg)
    local now = now_s()
    if now - last_warn_at >= 30 then
        last_warn_at = now
        core.log("warning", MOD .. ": " .. msg)
    end
end

-- Cache the last parsed document so an unchanged state.json is not re-parsed
-- 20 times per second.
local last_parsed_raw = nil
local last_parsed_state = nil

local function read_state_raw()
    local f = io.open(STATE_PATH, "rb")
    if not f then return nil end
    local raw = f:read(MAX_STATE_BYTES + 1)
    f:close()
    if type(raw) ~= "string" or #raw == 0 or #raw > MAX_STATE_BYTES then
        return nil
    end
    raw = trim(raw)
    if raw:sub(1, 1) ~= "{" or raw:sub(-1) ~= "}" then
        return nil
    end
    if raw == last_parsed_raw and last_parsed_state ~= nil then
        return raw, last_parsed_state
    end
    local ok, parsed = pcall(core.parse_json, raw)
    if not ok or type(parsed) ~= "table" then
        return nil
    end
    last_parsed_raw = raw
    last_parsed_state = parsed
    return raw, parsed
end

local function enqueue(raw, connected, now)
    if connected then
        if raw == last_enqueued_raw and last_enqueued_connected == true then
            return
        end
    else
        -- Coalesce disconnected frames to about one per second.
        if now - last_disconnected_at < DISCONNECTED_INTERVAL then
            return
        end
        last_disconnected_at = now
    end
    last_enqueued_raw = raw
    last_enqueued_connected = connected

    while #pending >= MAX_PENDING do
        table.remove(pending, 1)
        lost_count = lost_count + 1
    end
    pending[#pending + 1] = { seq = next_seq, raw = raw, t = now }
    next_seq = next_seq + 1
end

local function fail_in_flight(reason)
    local flight = in_flight
    in_flight = nil
    if flight then
        lost_count = lost_count + flight.count + flight.dropped
    end
    failures = failures + 1
    local base = math.min(BACKOFF_MAX, 0.5 * (2 ^ math.min(failures - 1, 4)))
    local jittered = base * (0.75 + math.random() * 0.5)
    local delay = math.min(BACKOFF_MAX, jittered)
    next_send_at = now_s() + delay
    runtime_warn("publish failed (" .. tostring(reason) .. "); backing off")
end

local function on_response(response)
    if not in_flight then return end
    local ok = type(response) == "table"
        and response.completed == true
        and response.succeeded == true
        and response.code == 200
    if ok then
        in_flight = nil
        failures = 0
        next_send_at = 0
    else
        local code = type(response) == "table" and response.code or "transport"
        fail_in_flight("code=" .. tostring(code))
    end
end

local function build_envelope(batch, first_seq, last_seq, dropped)
    local parts = {}
    for i = 1, #batch do
        local item = batch[i]
        parts[i] = '{"seq":' .. tostring(item.seq) .. ',"obs":' .. item.raw .. '}'
    end
    local dropped_part = ""
    if dropped and dropped > 0 then
        dropped_part = ',"dropped":' .. tostring(dropped)
    end
    return '{"v":1,"type":"batch","stream_id":' .. core.write_json(stream_id)
        .. ',"session_id":' .. core.write_json(SESSION_ID)
        .. ',"obs_schema":2,"obs_version":2'
        .. ',"first_seq":' .. tostring(first_seq)
        .. ',"last_seq":' .. tostring(last_seq)
        .. dropped_part
        .. ',"snapshots":[' .. table.concat(parts, ",") .. ']}'
end

local function try_send(now)
    if in_flight or #pending == 0 then return end
    if now < next_send_at then return end
    local oldest = pending[1]
    if #pending < MAX_PENDING and (now - oldest.t) < batch_interval then
        return
    end

    local batch = pending
    pending = {}
    local first_seq = batch[1].seq
    local last_seq = batch[#batch].seq
    local env_dropped = lost_count
    lost_count = 0

    local envelope = build_envelope(batch, first_seq, last_seq, env_dropped)
    local cok, compressed = pcall(core.compress, envelope, "deflate", 6)
    if not cok or type(compressed) ~= "string" or #compressed == 0
            or #compressed > MAX_WIRE_BYTES then
        -- Never send an oversized body; account for the lost snapshots.
        lost_count = lost_count + #batch + env_dropped
        failures = failures + 1
        local delay = math.min(BACKOFF_MAX,
            0.5 * (2 ^ math.min(failures - 1, 4)))
        next_send_at = now + math.min(BACKOFF_MAX, delay * (0.75 + math.random() * 0.5))
        runtime_warn("batch compression/size failure")
        return
    end

    in_flight = { count = #batch, dropped = env_dropped }
    local request = {
        url = BATCH_URL,
        timeout = HTTP_TIMEOUT,
        method = "POST",
        data = compressed,
        user_agent = "ferncove_observer/0.1",
        extra_headers = {
            "Authorization: Bearer " .. publish_token,
            "Content-Type: application/vnd.ferncove.envelope+json",
            "X-Ferncove-Encoding: deflate",
        },
        quiet = true,
    }
    local started = pcall(http_api.fetch, request, on_response)
    if not started then
        fail_in_flight("fetch_unavailable")
    end
end

local function on_globalstep(dtime)
    tick_accum = tick_accum + (dtime or 0)
    if tick_accum < GLOBALSTEP_INTERVAL then return end
    -- Avoid a burst of catch-up reads after a long frame.
    if tick_accum > GLOBALSTEP_INTERVAL * 4 then
        tick_accum = GLOBALSTEP_INTERVAL
    end
    tick_accum = 0
    local now = now_s()

    local raw, state = read_state_raw()
    if raw ~= nil then
        local name = state.player_name
        local connected = state.player_connected
        if state.schema == 2 and state.mode == "player"
                and type(name) == "string" and allowed_players[name] == true
                and type(connected) == "boolean" then
            enqueue(raw, connected, now)
        end
    end

    try_send(now)
end

core.register_globalstep(on_globalstep)
core.log("action", MOD .. ": observation publisher enabled for stream " .. stream_id)
