-- miniagi_collector: the small server-side shell that turns a bundled Luanti
-- world into a one-click recording session.
--
-- The desktop app writes <world>/miniagi_collector/session.json before it
-- starts the server, then watches status.json.  It can stop the take by
-- writing command.json.  No chat command is required from the player.
--
-- Protocol 1 commands: ping, save_stop, shutdown.  Every file write is
-- atomic; a retried command id is idempotent.

local MOD = "miniagi_collector"
local SCHEMA = 1
local PROTOCOL = 1
local POLL = 0.2
local STATUS_EVERY = 0.5
local READY_TIMEOUT = 30
local IDLE_SHUTDOWN = 30
local MAX_ERRORS = 20

local world = core.get_worldpath()
local dir = world .. "/miniagi_collector"
core.mkdir(dir)
local session_path = dir .. "/session.json"
local command_path = dir .. "/command.json"
local response_path = dir .. "/response.json"
local status_path = dir .. "/status.json"
local bridge_path = world .. "/miniagi_bridge/bridge.json"

local recorder = rawget(_G, "miniagi_recorder")

local function encode(v)
    local ok, text = pcall(core.write_json, v)
    if ok and text then return text end
    return nil
end

local function write_json(path, value)
    local text = encode(value)
    if not text then return false, "json" end
    if core.safe_file_write then
        return core.safe_file_write(path, text)
    end
    local tmp = path .. ".tmp"
    local f = io.open(tmp, "wb")
    if not f then return false, "open" end
    f:write(text)
    f:close()
    os.remove(path)
    return os.rename(tmp, path)
end

local function read_json(path)
    local f = io.open(path, "rb")
    if not f then return nil, "open" end
    local text = f:read("*a")
    f:close()
    local ok, value = pcall(core.parse_json, text)
    if not ok or type(value) ~= "table" then return nil, "json" end
    return value
end

local function setting(name, default)
    local v = core.settings:get(name)
    if v == nil or v == "" then return default end
    return v
end

local errors = {}
local function add_error(msg)
    msg = tostring(msg)
    errors[#errors + 1] = msg
    if #errors > MAX_ERRORS then table.remove(errors, 1) end
    core.log("error", MOD .. ": " .. msg)
end

local session = read_json(session_path)
local session_ok = type(session) == "table"
    and tonumber(session.schema) == SCHEMA
    and tonumber(session.protocol) == PROTOCOL
    and type(session.session_id) == "string" and session.session_id ~= ""
    and type(session.take_uid) == "string" and session.take_uid ~= ""
    and type(session.player) == "string"
    and session.player:match("^[%w_-]+$") ~= nil

if not session_ok then
    add_error("session.json missing or invalid")
    session = session or {}
end
if type(recorder) ~= "table" then
    add_error("miniagi_recorder API missing")
end

local expected = session.player or ""
local phase = session_ok and "starting" or "error"
local started = false
local join_at = nil
local retry_scheduled = false
local idle_scheduled = false
local last_command_id = nil
local last_response = nil
local last_replay = 0
local last_command = nil
local hud_id = nil
local last_hud = nil
local status_acc = 0
local poll_acc = 0

local function bridge_status()
    local b = read_json(bridge_path)
    if type(b) ~= "table" then return nil end
    local errs = b.errors
    if type(errs) ~= "table" or #errs == 0 then errs = nil end
    return {
        connected = b.connected == true,
        tick = tonumber(b.tick) or 0,
        view_tick = tonumber(b.view_tick) or 0,
        vox16_tick = tonumber(b.vox16_tick) or 0,
        errors = errs,
    }
end

local function recorder_status()
    if type(recorder) ~= "table" or not recorder.state or expected == "" then
        return nil
    end
    local ok, st = pcall(recorder.state, expected)
    if ok then return st end
    add_error("recorder state failed: " .. tostring(st))
    return nil
end

local function write_status()
    local p = expected ~= "" and core.get_player_by_name(expected) or nil
    local rec = recorder_status()
    local st = {
        schema = SCHEMA,
        protocol = PROTOCOL,
        collector_version = "0.1.0",
        recorder_schema = 2,
        session_id = session.session_id,
        take_uid = session.take_uid,
        phase = phase,
        server_ready = true,
        player = session.player,
        player_connected = p ~= nil,
        bridge = bridge_status(),
        recorder = rec,
        last_command = last_command,
        errors = #errors > 0 and errors or nil,
        updated = os.time(),
    }
    local ok, err = write_json(status_path, st)
    if not ok then
        -- Do not recurse into add_error: write_status is the error reporter.
        core.log("error", MOD .. ": status write failed: " .. tostring(err))
    end
end

local function sane_pos(pos)
    if type(pos) ~= "table" or not pos.x or not pos.y or not pos.z then
        return false
    end
    if pos.y <= -100 or pos.y >= 400 then return false end
    -- The fresh-world transient reported by the bridge before mapgen settles.
    if math.abs(pos.x - 31007) < 1 and math.abs(pos.z - 31007) < 1 then
        return false
    end
    return true
end

local function try_start()
    if not session_ok or started or phase == "error" or phase == "stopped" then
        return
    end
    local player = core.get_player_by_name(expected)
    if not player then
        phase = "awaiting_join"
        return
    end
    if not join_at then join_at = os.time() end
    if os.time() - join_at > READY_TIMEOUT then
        phase = "error"
        add_error("recording did not become ready within " .. READY_TIMEOUT .. "s")
        write_status()
        return
    end
    local pos = player:get_pos()
    local b = bridge_status()
    if not sane_pos(pos) or not b or not b.connected
            or b.view_tick <= 0 or b.vox16_tick <= 0 then
        phase = "awaiting_join"
        if not retry_scheduled then
            retry_scheduled = true
            core.after(0.5, function()
                retry_scheduled = false
                try_start()
            end)
        end
        return
    end
    local ok, res = recorder.start_ex(expected, {
        note = session.note or "",
        take_uid = session.take_uid,
        session_id = session.session_id,
        world_id = session.world_id,
        auto_good_on_leave = session.auto_good_on_leave ~= false,
    })
    if ok then
        started = true
        phase = "recording"
        core.chat_send_player(expected, core.colorize("#3FD08A",
            "Recording started. Stop & Save in Ferncove Recorder, or close the game to finish."))
        core.log("action", string.format("%s: started %s (%s)",
            MOD, tostring(res.take), tostring(res.take_uid)))
    else
        phase = "error"
        add_error("recorder start failed: " .. tostring(res))
    end
    write_status()
end

local function schedule_idle_shutdown()
    if idle_scheduled then return end
    idle_scheduled = true
    core.after(IDLE_SHUTDOWN, function()
        if #core.get_connected_players() == 0 then
            phase = "shutting_down"
            write_status()
            core.log("action", MOD .. ": idle, shutting down")
            core.request_shutdown()
        end
    end)
end

local function respond(cmd, ok, code, err, extra)
    local res = {
        v = 1,
        id = cmd.id,
        session_id = session.session_id,
        ok = ok,
        code = code,
        error = err,
        recorder = recorder_status(),
    }
    if extra then
        for k, v in pairs(extra) do res[k] = v end
    end
    last_response = res
    last_replay = os.time()
    write_json(response_path, res)
    last_command = { id = cmd.id, cmd = cmd.cmd, ok = ok, code = code }
end

local function stop_active(quality, source, reason)
    if type(recorder) ~= "table" or not recorder.stop then
        return false, "recorder API missing"
    end
    local ok, res = recorder.stop(expected, reason or "collector_stop", {
        take_uid = session.take_uid,
        quality = quality,
        quality_source = source,
    })
    if not ok then return false, tostring(res) end
    return true, res
end

local function handle_command(cmd)
    if type(cmd) ~= "table" then return end
    if type(cmd.id) ~= "string" or cmd.id == "" then
        add_error("command without id")
        return
    end
    if cmd.id == last_command_id then
        -- A retry of a command whose response may have been missed.
        if last_response and os.time() - last_replay >= 2 then
            last_replay = os.time()
            write_json(response_path, last_response)
        end
        return
    end
    last_command_id = cmd.id
    if tonumber(cmd.v) ~= 1 then
        respond(cmd, false, "bad_version", "unsupported command version")
        return
    end
    if not session_ok then
        respond(cmd, false, "no_session", "collector session is invalid")
        return
    end
    if cmd.session_id ~= session.session_id then
        respond(cmd, false, "stale_session", "command belongs to another session")
        return
    end
    local action = cmd.cmd
    if action == "ping" then
        respond(cmd, true, "pong", nil)
    elseif action == "save_stop" then
        local quality = cmd.quality == "bad" and "bad" or "good"
        local ok, res = stop_active(quality, "collector", "collector_stop")
        if ok then
            phase = "stopped"
            local code = res and res.already_stopped and "already_saved" or "saved"
            respond(cmd, true, code, nil)
        else
            respond(cmd, false, "stop_failed", res)
        end
    elseif action == "shutdown" then
        local st = recorder_status()
        if st and st.active then
            stop_active("good", "collector_shutdown", "collector_shutdown")
        end
        phase = "shutting_down"
        respond(cmd, true, "shutting_down", nil)
        write_status()
        core.after(0.3, function() core.request_shutdown() end)
    else
        respond(cmd, false, "unknown_command", "unknown command: " .. tostring(action))
    end
    write_status()
end

local function update_hud()
    local player = expected ~= "" and core.get_player_by_name(expected) or nil
    if not player then
        hud_id = nil
        last_hud = nil
        return
    end
    local text, color
    if phase == "recording" then
        local rec = recorder_status()
        local secs = rec and math.floor((rec.ticks or 0) / 20) or 0
        text = string.format("REC  Ferncove Recorder   %02d:%02d   Stop in the app",
            math.floor(secs / 60), secs % 60)
        color = 0xFF3FD08A
    elseif phase == "starting" or phase == "awaiting_join" then
        text = "Ferncove Recorder: preparing recording..."
        color = 0xFFFFCC66
    elseif phase == "stopped" then
        text = "Session saved - you can close the game"
        color = 0xFF63B3FF
    elseif phase == "shutting_down" then
        text = "Saving session..."
        color = 0xFF63B3FF
    else
        text = "Ferncove Recorder: " .. phase
        color = 0xFFFF6B7A
    end
    if text == last_hud then return end
    last_hud = text
    if hud_id and player:hud_get(hud_id) then
        player:hud_change(hud_id, "text", text)
        player:hud_change(hud_id, "number", color)
    else
        hud_id = player:hud_add({
            type = "text",
            position = { x = 0.5, y = 0 },
            offset = { x = 0, y = 8 },
            alignment = { x = 0, y = 1 },
            text = text,
            number = color,
            size = { x = 1.0, y = 1.0 },
            z_index = 70,
        })
    end
end

core.register_on_joinplayer(function(player)
    local name = player:get_player_name()
    if name ~= expected then
        core.chat_send_player(name, "Ferncove Recorder: this world records " ..
            expected .. " only.")
        return
    end
    join_at = os.time()
    phase = "awaiting_join"
    core.chat_send_player(name, "Ferncove Recorder: recording starts automatically. " ..
        "Stop & Save in the app, or close the game to finish.")
    core.after(0.5, update_hud)
    try_start()
end)

core.register_on_leaveplayer(function(player)
    local name = player:get_player_name()
    if name ~= expected then return end
    local st = recorder_status()
    if st and st.active and st.quality == "untagged"
            and session.auto_good_on_leave ~= false and type(recorder) == "table"
            and recorder.tag then
        recorder.tag(name, "good", "auto_player_left")
    end
    phase = "stopped"
    hud_id = nil
    last_hud = nil
    write_status()
    schedule_idle_shutdown()
end)

core.register_globalstep(function(dtime)
    poll_acc = poll_acc + dtime
    if poll_acc >= POLL then
        poll_acc = 0
        local cmd = read_json(command_path)
        if type(cmd) == "table" then handle_command(cmd) end
    end
    status_acc = status_acc + dtime
    if status_acc >= STATUS_EVERY then
        status_acc = 0
        write_status()
        update_hud()
    end
end)

-- write_status() calls core.get_player_by_name(), which is not allowed during
-- script init.  Defer the first snapshot until the server is running.
core.after(0.1, write_status)
core.log("action", string.format("%s: loaded; session %s, player %s, quiet recorder %s",
    MOD, tostring(session.session_id), expected,
    tostring(setting("miniagi.recorder.quiet", "false"))))
