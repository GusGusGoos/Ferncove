-- miniagi_recorder: one continuous human gameplay recording, tick-locked.
--
-- One JSONL row per 20 Hz control tick, written *before* the control it
-- explains:
--
--   row.tick        the control tick (1,2,3...)
--   row.state       the engine state at the start of that tick (from the
--                   previous row's sample): pos, velocity, look, hp, hunger,
--                   breath, full inventory, wielded slot
--   row.controls    the keys held during the tick
--   row.action      the factorised action the trainer imitates
--   row.br_*        the bridge observation that was current this tick:
--                   flags, dimension, gamemode, target, and on capture ticks
--                   the 48x27 `view` render and the 16^3 `vox16` frame
--
-- In Luanti, `register_globalstep` runs after the server step that consumed the
-- player's last TOSERVER_PLAYERPOS packet.  The controls sampled here caused
-- the transition prev_state -> current_state, so the row pairs prev_state with
-- the current controls.  The eye is captured by the bridge at 5 Hz; a 5 Hz
-- view is therefore attached to the four 20 Hz control rows that follow it.
--
-- There are no task labels and no goal compass in a row.  The player is simply
-- recorded; subgoals and segment boundaries are derived afterwards.
--
-- Commands:
--   /rec start [note]
--   /rec stop
--   /rec good | /rec bad
--   /rec note <text>
--   /rec status
--
-- Files: <recordings>/<player>/<take>/NNNNNN.jsonl + meta.json.  Shards are
-- written to `.tmp` and renamed when closed, so a reader never sees a partial
-- shard.  Dropped ticks, write errors and bridge read errors are counted in
-- meta.json, never silently discarded.

local MOD = "miniagi_recorder"
local TICK = 0.05
local SHARD_TICKS = 2000          -- 100 seconds at 20 Hz
local MAX_BATCH = 2

local function setting(name, default)
    local v = core.settings:get(name)
    if v == nil or v == "" then return default end
    return v
end

local function setting_bool(name, default)
    local v = core.settings:get(name)
    if v == nil or v == "" then return default end
    v = v:lower()
    return v == "true" or v == "1" or v == "yes" or v == "on"
end

-- Collector mode hides the technical /rec HUD and join hint; the collector mod
-- draws a plain-language REC indicator instead.  Operators keep the old HUD.
local QUIET = setting_bool("miniagi.recorder.quiet", false)

local recordings_root = setting("miniagi.recordings_dir", core.get_worldpath() .. "/recordings")
recordings_root = recordings_root:gsub("\\", "/")
core.mkdir(recordings_root)

local bridge_state_path = core.get_worldpath() .. "/miniagi_bridge/state.json"

-- ---------------------------------------------------------------------------
-- Small helpers
-- ---------------------------------------------------------------------------
local function encode(v)
    local ok, text = pcall(core.write_json, v)
    if ok and text then return text end
    return nil
end

local function write_atomic(path, text)
    if not text then return false, "json" end
    if core.safe_file_write then return core.safe_file_write(path, text) end
    local tmp = path .. ".tmp"
    local f = io.open(tmp, "wb")
    if not f then return false, "open" end
    f:write(text); f:close()
    os.remove(path)
    return os.rename(tmp, path)
end

-- Status files must not leak absolute Windows paths.  Takes live under the
-- world by default; return a world-relative path when possible.
local function relative_dir(dir)
    local wp = core.get_worldpath():gsub("\\", "/")
    dir = dir:gsub("\\", "/")
    if dir:sub(1, #wp + 1) == wp .. "/" then return dir:sub(#wp + 2) end
    return dir
end

local function wrap(a)
    while a > math.pi do a = a - 2 * math.pi end
    while a <= -math.pi do a = a + 2 * math.pi end
    return a
end

local function round(x)
    if x >= 0 then return math.floor(x + 0.5) end
    return math.ceil(x - 0.5)
end

local function atan2(y, x)
    if math.atan2 then return math.atan2(y, x) end
    return math.atan(y, x)
end

-- The bridge's player-mode observation.  Absent or unreadable is reported, not
-- invented: the row simply carries no br_* fields for that tick.
local function read_bridge_state()
    local f = io.open(bridge_state_path, "rb")
    if not f then return nil, "open" end
    local text = f:read("*a")
    f:close()
    local ok, st = pcall(core.parse_json, text)
    if not ok or type(st) ~= "table" then return nil, "json" end
    return st, nil
end

local function inv_list(player, listname)
    local out = {}
    local inv = player:get_inventory()
    local list = inv:get_list(listname) or {}
    for i, stack in ipairs(list) do
        if stack and not stack:is_empty() then
            out[#out + 1] = {
                slot = i, item = stack:get_name(), count = stack:get_count(),
                wear = stack.get_wear and stack:get_wear() or 0,
            }
        end
    end
    return out
end

local function list_size(player, listname)
    local inv = player:get_inventory()
    return inv:get_size(listname), inv:get_width(listname)
end

local function read_hunger(player, fallback)
    local mh = rawget(_G, "mcl_hunger")
    if type(mh) == "table" and mh.active and type(mh.get_hunger) == "function" then
        local ok, value = pcall(mh.get_hunger, player)
        if ok and tonumber(value) then return tonumber(value), "mcl_hunger" end
    end
    local ok, meta = pcall(function() return player:get_meta() end)
    if ok and meta then
        local value = tonumber(meta:get_string("mcl_hunger:hunger"))
        if value then return value, "mcl_hunger_meta" end
    end
    return fallback or 20, "estimate"
end

local function sample(player)
    local pos = player:get_pos()
    local dir = player:get_look_dir()
    local yaw = atan2(dir.x, dir.z)
    local pitch = math.asin(math.max(-1, math.min(1, dir.y)))
    local vel = { x = 0, y = 0, z = 0 }
    local ok, v = pcall(function() return player:get_velocity() end)
    if ok and v then vel = { x = v.x or 0, y = v.y or 0, z = v.z or 0 } end
    local breath = nil
    local okb, b = pcall(function() return player:get_breath() end)
    if okb and tonumber(b) then breath = tonumber(b) end
    return {
        pos = { x = pos.x, y = pos.y, z = pos.z },
        vel = vel,
        look_dir = { x = dir.x, y = dir.y, z = dir.z },
        yaw = yaw,
        pitch = pitch,
        hp = player:get_hp() or 20,
        breath = breath,
        hotbar9 = player:get_wield_index() or 1,
    }
end

-- The factorised action, by the same rules as tokens.rs::ActionCode.  The
-- injector understands the continuous fields; these are the training labels.
local YAW_STEP = 0.02      -- tokens.rs YAW_STEP: radians per look token
local PITCH_STEP = 0.02    -- tokens.rs PITCH_STEP
local function controls_to_action(c, dyaw, dpitch, hotbar9)
    local mv = 0
    if c.up and not c.down then mv = 1
    elseif c.down and not c.up then mv = 2
    elseif c.left and not c.right then mv = 3
    elseif c.right and not c.left then mv = 4 end
    -- yaw: -4..4 steps, encoded 0..8
    local yaw = math.max(-4, math.min(4, round(dyaw / YAW_STEP))) + 4
    -- pitch: -2..2 steps, encoded 0..4
    local pitch = math.max(-2, math.min(2, round(dpitch / PITCH_STEP))) + 2
    local buttons = 0
    if c.jump then buttons = buttons + 1 end
    if c.sneak then buttons = buttons + 2 end
    if c.aux1 or c.sprint then buttons = buttons + 4 end
    if c.dig then buttons = buttons + 8 end
    if c.place then buttons = buttons + 16 end
    return {
        mv = mv,                    -- 0 stop, 1 fwd, 2 back, 3 left, 4 right
        yaw = yaw,                  -- 0..8 = -4..4 steps of YAW_STEP
        pitch = pitch,              -- 0..4 = -2..2 steps of PITCH_STEP
        buttons = buttons,          -- tokens.rs BTN_* bit mask
        hotbar = math.max(0, math.min(9, hotbar9)),  -- 0 keep, 1..9 select
    }
end

-- ---------------------------------------------------------------------------
-- Recording state
-- ---------------------------------------------------------------------------
local recs = {}       -- name -> active take
local last = {}       -- name -> most recent take (for /rec good after stop)

local function meta_of(rec)
    return {
        v = 2,
        schema = 2,
        -- `take` is the stable take identity (same as take_uid) in exported
        -- bundles and in schema-2 metadata; the local folder name stays rec.take.
        take = rec.take_uid or rec.take,
        player = rec.player,
        quality = rec.quality,
        note = rec.note,
        notes = rec.notes,
        started = rec.started,
        ended = rec.ended,
        ticks = rec.ticks,
        dropped = rec.dropped,
        shards = rec.shard,
        write_errors = rec.write_errors,
        state_errors = rec.state_errors,
        convention = "state_before_control",
        tick_hz = 20,
        eye_hz = 5,
        vox16_hz = 5,
        bridge_obs = "schema 2 player mode",
        -- Additive collector provenance.  Schema 2 readers ignore these.
        take_uid = rec.take_uid,
        session_id = rec.session_id,
        world_id = rec.world_id,
        quality_source = rec.quality_source,
        stop_reason = rec.stop_reason,
        finalized = rec.finalized == true,
        recovered = rec.recovered == true,
    }
end

local function write_meta(rec)
    rec.ended = os.time()
    local ok, err = write_atomic(rec.dir .. "/meta.json", encode(meta_of(rec)))
    if not ok then
        rec.write_errors = (rec.write_errors or 0) + 1
        core.log("error", MOD .. ": meta write failed: " .. tostring(err))
    end
end

local function open_shard(rec)
    local next_shard = (rec.shard or 0) + 1
    local final_path = string.format("%s/%06d.jsonl", rec.dir, next_shard)
    local tmp_path = final_path .. ".tmp"
    local fd = io.open(tmp_path, "wb")
    if not fd then
        -- Do not advance the shard index on a failed open: on a full disk the
        -- old code created a new empty shard path every tick.
        rec.write_errors = (rec.write_errors or 0) + 1
        core.log("error", MOD .. ": cannot open " .. tmp_path)
        return false
    end
    rec.shard = next_shard
    rec.final_path = final_path
    rec.tmp_path = tmp_path
    rec.fd = fd
    rec.lines = 0
    return true
end

local function close_shard(rec)
    if rec.fd then
        rec.fd:flush()
        rec.fd:close()
        rec.fd = nil
    end
    if rec.tmp_path and rec.final_path then
        os.remove(rec.final_path)
        local ok, err = os.rename(rec.tmp_path, rec.final_path)
        if not ok then
            rec.write_errors = (rec.write_errors or 0) + 1
            core.log("error", MOD .. ": shard rename failed: " .. tostring(err))
        end
    end
    rec.tmp_path, rec.final_path = nil, nil
end

local function stop_rec(name, why, opts)
    local rec = recs[name]
    if not rec then return nil end
    close_shard(rec)
    recs[name] = nil
    opts = opts or {}
    if opts.quality then
        rec.quality = opts.quality
        rec.quality_source = opts.quality_source or rec.quality_source
    end
    rec.stop_reason = why or "command"
    rec.finalized = true
    rec.ended = os.time()
    write_meta(rec)
    last[name] = rec
    core.log("action", string.format("%s: stopped %s (%s), %d ticks, %d dropped",
        MOD, rec.take, why or "command", rec.ticks, rec.dropped))
    return rec
end

local function record_tick(rec, server_tick, player)
    if not player then
        stop_rec(rec.player, "player left")
        return
    end
    -- A portal or teleport can briefly return no position.  That is not a
    -- player leave (on_leaveplayer handles a real leave); skip the tick and
    -- keep recording rather than ending a two-hour take.
    if not player:get_pos() then
        rec.state_errors = (rec.state_errors or 0) + 1
        rec.dropped = (rec.dropped or 0) + 1
        return
    end
    local cur = sample(player)
    if not rec.prev then
        -- First tick: no previous state, so there is no (s_t, a_t) pair yet.
        -- Read real Mineclonia hunger when available; fall back only when the
        -- game has no mcl_hunger.
        rec.prev = cur
        rec.hunger, rec.hunger_source = read_hunger(player, 20)
        return
    end
    local p = rec.prev
    local dyaw = wrap(cur.yaw - p.yaw)
    local dpitch = cur.pitch - p.pitch
    local c = player:get_player_control()
    -- A hotbar slot is an action only when it changed in this tick; otherwise
    -- 0 means "keep the current one", matching the injector.
    local slot = 0
    if cur.hotbar9 ~= p.hotbar9 then slot = cur.hotbar9 end

    -- Mineclonia's mcl_hunger is authoritative; only the no-hunger-game path
    -- estimates.  Food eaten this tick is not inferred from counts.
    local hunger_before, hunger_source = read_hunger(player, rec.hunger or 20)
    if hunger_source == "estimate" then
        rec.hunger = math.max(0, math.min(20, hunger_before - 1 / 80))
    else
        rec.hunger = hunger_before
    end
    rec.hunger_source = hunger_source

    local st, st_err = read_bridge_state()
    if not st then
        rec.state_errors = (rec.state_errors or 0) + 1
    end

    rec.ticks = rec.ticks + 1
    local main_size, main_width = list_size(player, "main")
    local craft_size, craft_width = list_size(player, "craft")
    local row = {
        v = 2,
        tick = rec.ticks,
        server_tick = server_tick,
        t = os.time(),
        t_us = core.get_us_time and math.floor(core.get_us_time()) or 0,
        name = rec.player,
        pos = p.pos,
        vel = p.vel,
        look_dir = p.look_dir,
        yaw = p.yaw,
        pitch = p.pitch,
        dyaw = dyaw,
        dpitch = dpitch,
        controls = {
            up = c.up or false, down = c.down or false,
            left = c.left or false, right = c.right or false,
            jump = c.jump or false, sneak = c.sneak or false,
            sprint = (c.aux1 or c.sprint) or false,
            dig = c.dig or false, place = c.place or false,
            zoom = c.zoom or false, aux1 = c.aux1 or false,
        },
        action = controls_to_action(c, dyaw, dpitch, slot),
        hotbar9 = p.hotbar9,
        inventory_v2 = {
            main = inv_list(player, "main"),
            craft = inv_list(player, "craft"),
            armor = inv_list(player, "armor"),
            offhand = inv_list(player, "offhand"),
            hand = inv_list(player, "hand"),
            main_size = main_size,
            main_width = main_width,
            craft_size = craft_size,
            craft_width = craft_width,
        },
        hp = p.hp,
        breath = p.breath,
        hunger = hunger_before,
        hunger_source = hunger_source,
        quality = rec.quality,
        note = rec.note,
        dropped = rec.dropped,
    }

    -- The bridge observation is the eye and the exact crosshair.  A new view
    -- is attached once; the next three control rows reuse no copy, they simply
    -- have no `view` field, which keeps the 5 Hz eye distinct from 20 Hz play.
    if st then
        row.br_tick = st.tick
        row.br_t_us = st.t_us
        row.br_connected = st.player_connected
        row.br_flags = st.flags
        row.br_dimension = st.dimension
        row.br_gamemode = st.gamemode
        row.br_target = st.target
        -- State features the tokenizer needs that are not in the sampled
        -- position/inventory block above.  They belong to the same bridge tick
        -- as `view`; without them the 16-feature state vector is incomplete.
        row.server_time = st.server_time
        row.tod = st.tod
        row.day_count = st.day_count
        row.xp = st.xp
        row.wielded = st.wielded
        row.wield_index = st.wield_index
        if st.view and st.view_tick and st.view_tick ~= rec.last_view_tick then
            rec.last_view_tick = st.view_tick
            row.view_tick = st.view_tick
            row.view = st.view
        end
        if st.vox16 and st.vox16_tick and st.vox16_tick ~= rec.last_vox_tick then
            rec.last_vox_tick = st.vox16_tick
            row.vox16_tick = st.vox16_tick
            row.vox16 = st.vox16
        end
    end

    local text = encode(row)
    if not text then
        rec.write_errors = (rec.write_errors or 0) + 1
        return
    end
    if not rec.fd then open_shard(rec) end
    if rec.fd then
        local ok = rec.fd:write(text, "\n")
        if ok then
            rec.lines = (rec.lines or 0) + 1
            -- Flush once per second: survives a crash without fsyncing 20x/s.
            if rec.lines % 20 == 0 then rec.fd:flush() end
        else
            rec.write_errors = (rec.write_errors or 0) + 1
        end
    end
    if rec.lines and rec.lines >= SHARD_TICKS then
        close_shard(rec)
        open_shard(rec)
    end
    rec.prev = cur
end

-- ---------------------------------------------------------------------------
-- Commands
-- ---------------------------------------------------------------------------
-- A collector session is identified by session_id/take_uid, not by the
-- human-readable take directory.  Refuse to create a second take for the same
-- session if the app retries a start command.
local function take_with_id(name, take_uid, session_id)
    local pdir = recordings_root .. "/" .. name
    for _, t in ipairs(core.get_dir_list(pdir, true) or {}) do
        local f = io.open(pdir .. "/" .. t .. "/meta.json", "rb")
        if f then
            local text = f:read("*a")
            f:close()
            local ok, m = pcall(core.parse_json, text)
            if ok and type(m) == "table" then
                if take_uid and m.take_uid == take_uid then return t end
                if session_id and m.session_id == session_id then return t end
            end
        end
    end
    return nil
end

local function start_session(name, opts)
    local player = core.get_player_by_name(name)
    if not player then return false, "no player" end
    if recs[name] then return false, "already recording; /rec stop first" end
    opts = opts or {}
    local note = (opts.note or ""):gsub("^%s+", ""):gsub("%s+$", "")
    local take_uid = opts.take_uid and tostring(opts.take_uid) or nil
    local session_id = opts.session_id and tostring(opts.session_id) or nil
    local world_id = opts.world_id and tostring(opts.world_id) or nil
    if take_uid == "" then take_uid = nil end
    if session_id == "" then session_id = nil end
    if world_id == "" then world_id = nil end
    local dup = take_with_id(name, take_uid, session_id)
    if dup then return false, "duplicate take for session: " .. dup end
    local stamp = os.date("%Y%m%d-%H%M%S")
    local pdir = recordings_root .. "/" .. name
    local take, tdir
    for _ = 1, 100 do
        take = string.format("%s-%04d", stamp, math.random(0, 9999))
        tdir = pdir .. "/" .. take
        if not core.path_exists(tdir) then break end
        take, tdir = nil, nil
    end
    if not take then return false, "cannot allocate a unique take directory" end
    core.mkdir(pdir)
    core.mkdir(tdir)
    local rec = {
        player = name, take = take, dir = tdir,
        take_uid = take_uid, session_id = session_id, world_id = world_id,
        started = os.time(), ended = os.time(), ticks = 0, dropped = 0,
        shard = 0, write_errors = 0, state_errors = 0, quality = "untagged",
        note = note, notes = {},
        last_view_tick = nil, last_vox_tick = nil,
        auto_good_on_leave = opts.auto_good_on_leave == true,
        finalized = false,
    }
    if note ~= "" then rec.notes[1] = note end
    recs[name] = rec
    write_meta(rec)
    open_shard(rec)
    return true, {
        take = take, dir = relative_dir(tdir), note = note,
        take_uid = take_uid, session_id = session_id,
    }
end

local function start_rec(name, note)
    local ok, res = start_session(name, { note = note })
    if not ok then return false, res end
    return true, string.format("recording -> %s (note %q)", res.dir, note or "")
end

local function status_text(name)
    local rec = recs[name]
    if not rec then
        local l = last[name]
        if not l then return "rec: idle. /rec start [note]" end
        return string.format("rec: last %s note %q %d ticks, quality %s",
            l.take, l.note, l.ticks, l.quality)
    end
    return string.format("rec: %s note %q %d ticks (%ds), shard %d, dropped %d, state_errors %d, quality %s",
        rec.take, rec.note, rec.ticks, rec.ticks * TICK, rec.shard,
        rec.dropped, rec.state_errors or 0, rec.quality)
end

-- Structured state for the collector app.  No absolute paths; no bridge data.
local function state_of(name)
    local rec = recs[name] or last[name]
    if not rec then return nil end
    local rel = relative_dir(rec.dir)
    if rel:match("^%a:") or rel:sub(1, 1) == "/" then rel = nil end
    return {
        active = recs[name] ~= nil,
        take = rec.take,
        take_uid = rec.take_uid,
        session_id = rec.session_id,
        world_id = rec.world_id,
        note = rec.note,
        quality = rec.quality,
        quality_source = rec.quality_source,
        ticks = rec.ticks,
        dropped = rec.dropped,
        shards = rec.shard,
        state_errors = rec.state_errors,
        write_errors = rec.write_errors,
        started = rec.started,
        ended = rec.ended,
        finalized = rec.finalized == true,
        stop_reason = rec.stop_reason,
        recovered = rec.recovered == true,
        take_dir = rel,
    }
end

local function tag_rec(name, quality, source)
    if quality ~= "good" and quality ~= "bad" then
        return false, "quality must be good or bad"
    end
    local rec = recs[name] or last[name]
    if not rec then return false, "no take to tag" end
    rec.quality = quality
    rec.quality_source = source or "command"
    write_meta(rec)
    return true, { take = rec.take, quality = rec.quality, take_uid = rec.take_uid }
end

-- Idempotent stop used by the collector.  A retried command for an already
-- stopped take is a success, not an error.
local function stop_api(name, reason, opts)
    opts = opts or {}
    local rec = recs[name]
    if not rec then
        local l = last[name]
        if l and (not opts.take_uid or not l.take_uid or l.take_uid == opts.take_uid) then
            if opts.quality then
                l.quality = opts.quality
                l.quality_source = opts.quality_source or l.quality_source
            end
            l.finalized = true
            l.stop_reason = l.stop_reason or "already_stopped"
            write_meta(l)
            return true, { already_stopped = true, state = state_of(name) }
        end
        return false, "not recording"
    end
    if opts.take_uid and rec.take_uid and rec.take_uid ~= opts.take_uid then
        return false, "take mismatch"
    end
    if opts.quality then
        rec.quality = opts.quality
        rec.quality_source = opts.quality_source or rec.quality_source
    end
    stop_rec(name, reason or "command")
    return true, { already_stopped = false, state = state_of(name) }
end

core.register_chatcommand("rec", {
    params = "start [note] | stop | good | bad | note <text> | status",
    description = "Record a continuous human demonstration",
    func = function(name, param)
        param = param or ""
        local cmd, rest = param:match("^%s*(%S*)%s*(.-)%s*$")
        cmd = (cmd or ""):lower()
        if cmd == "start" then
            local ok, msg = start_rec(name, rest)
            return ok, core.colorize(ok and "#3FD08A" or "#FF6B7A", msg)
        elseif cmd == "stop" then
            local active = recs[name]
            if active and active.quality == "untagged" then
                return false, "tag the take first: /rec good or /rec bad, then /rec stop"
            end
            local rec = stop_rec(name, "command")
            if not rec then return false, "not recording" end
            return true, core.colorize("#3FD08A", string.format(
                "saved %s: %d ticks, %d dropped, %d shards, quality %s",
                rec.take, rec.ticks, rec.dropped, rec.shard, rec.quality))
        elseif cmd == "good" or cmd == "bad" then
            local ok, res = tag_rec(name, cmd, "command")
            if not ok then return false, res end
            return true, core.colorize("#FFCC66", "take " .. res.take .. " -> " .. res.quality)
        elseif cmd == "note" then
            local rec = recs[name] or last[name]
            if not rec then return false, "no take for a note" end
            if rest == "" then return false, "usage: /rec note <text>" end
            rec.note = rest
            rec.notes[#rec.notes + 1] = rest
            write_meta(rec)
            return true, "note added: " .. rest
        elseif cmd == "status" or cmd == "" then
            return true, status_text(name)
        end
        return false, "usage: /rec start [note] | stop | good | bad | note <text> | status"
    end,
})

-- A server-side API so the collector, a test harness or an operator tool can
-- start, stop and tag a take without typing chat.
_G.miniagi_recorder = {
    start = start_rec,
    start_ex = start_session,
    stop = stop_api,
    tag = tag_rec,
    state = state_of,
    status = status_text,
}

-- ---------------------------------------------------------------------------
-- HUD
-- ---------------------------------------------------------------------------
local hud_ids = {}
local last_hud = {}

local bridge_cache = { at = 0, text = "bridge: offline" }

local function hud_text(name)
    local rec_line = status_text(name)
    local now = os.time()
    if now - bridge_cache.at >= 1 then
        bridge_cache.at = now
        local st = read_bridge_state()
        if st and st.player_connected then
            local vt = st.view_tick and tostring(st.view_tick) or "-"
            bridge_cache.text = string.format(
                "bridge: hp %.0f hunger %s view %s", st.hp or 0,
                st.hunger and string.format("%.0f", st.hunger) or "?",
                vt)
        else
            bridge_cache.text = "bridge: no connected player"
        end
    end
    return rec_line .. "\n" .. bridge_cache.text
end

local function update_huds()
    if QUIET then return end
    for _, player in ipairs(core.get_connected_players()) do
        local name = player:get_player_name()
        local text = hud_text(name)
        if last_hud[name] ~= text then
            last_hud[name] = text
            local id = hud_ids[name]
            if id and player:hud_get(id) then
                player:hud_change(id, "text", text)
            else
                hud_ids[name] = player:hud_add({
                    type = "text",
                    position = { x = 0.5, y = 0 },
                    offset = { x = 0, y = 6 },
                    alignment = { x = 0, y = 1 },
                    text = text,
                    number = 0xFFE6EDF3,
                    -- Both axes are required by the 5.18 HUD validator.
                    size = { x = 1.0, y = 1.0 },
                    z_index = 60,
                })
            end
        end
    end
end

core.register_on_joinplayer(function(player)
    local name = player:get_player_name()
    core.after(0.5, function() update_huds() end)
    if not QUIET then
        core.chat_send_player(name, core.colorize("#63B3FF",
            "miniagi recorder: /rec start [note]"))
    end
end)

core.register_on_leaveplayer(function(player)
    local name = player:get_player_name()
    local rec = recs[name]
    if rec then
        -- Closing the game window is a valid finish for a collector session.
        -- Tag before stop so the final meta.json is already usable.
        if rec.auto_good_on_leave and rec.quality == "untagged" then
            rec.quality = "good"
            rec.quality_source = "auto_player_left"
        end
        stop_rec(name, "player_left")
    end
    hud_ids[name] = nil
    last_hud[name] = nil
end)

-- A clean server shutdown must finalize every active take: without this the
-- last shard stays `.tmp` and meta.json keeps a stale tick count.
core.register_on_shutdown(function()
    for name in pairs(recs) do
        stop_rec(name, "shutdown")
    end
end)

-- Recover shards left as `.tmp` by a crash: the shard index is unique, so a
-- rename is safe when the final name does not exist.
local function truncate_partial(path)
    local f = io.open(path, "rb")
    if not f then return end
    local data = f:read("*a")
    f:close()
    local cut = data:match(".*()\n")
    if not cut then
        os.remove(path)
        return
    end
    if cut < #data then
        local w = io.open(path, "wb")
        if w then
            w:write(data:sub(1, cut))
            w:close()
        end
    end
end

local function recover(root)
    for _, p in ipairs(core.get_dir_list(root, true) or {}) do
        local pdir = root .. "/" .. p
        for _, t in ipairs(core.get_dir_list(pdir, true) or {}) do
            local tdir = pdir .. "/" .. t
            for _, f in ipairs(core.get_dir_list(tdir, false) or {}) do
                if f:match("%.jsonl%.tmp$") then
                    local final = f:gsub("%.tmp$", "")
                    if not core.path_exists(tdir .. "/" .. final) then
                        -- A crash can leave a torn last line.  Keep complete
                        -- rows only; the checker would otherwise reject it.
                        truncate_partial(tdir .. "/" .. f)
                        os.rename(tdir .. "/" .. f, tdir .. "/" .. final)
                    end
                end
            end
        end
    end
end
recover(recordings_root)

-- ---------------------------------------------------------------------------
-- 20 Hz loop
-- ---------------------------------------------------------------------------
local acc = 0
local server_tick = 0

core.register_globalstep(function(dtime)
    acc = acc + dtime
    local budget = MAX_BATCH
    while acc >= TICK and budget > 0 do
        acc = acc - TICK
        server_tick = server_tick + 1
        for name, rec in pairs(recs) do
            local player = core.get_player_by_name(name)
            if player then record_tick(rec, server_tick, player) end
        end
        budget = budget - 1
    end
    if acc >= TICK then
        -- A long stall: drop the backlog rather than replaying stale ticks.
        local lost = math.floor(acc / TICK)
        acc = acc - lost * TICK
        for _, rec in pairs(recs) do rec.dropped = rec.dropped + lost end
    end
    if server_tick % 20 == 0 then update_huds() end
end)

core.log("action", MOD .. ": recordings dir " .. recordings_root)
