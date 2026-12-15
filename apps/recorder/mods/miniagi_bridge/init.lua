-- miniagi_bridge: a file bridge between a Luanti world and the Rust game NPC.
--
-- The engine sandbox has no sockets.  Every 20 Hz control tick the mod writes
-- the NPC observation to state.json.  `request=true` marks the four ticks where
-- it wants a new action chunk; `request=false` observations keep `seq` and let
-- the dashboard and the autotest see 20 Hz state.  The Rust process is
-- `miniagi game bridge --dir <world>/miniagi_bridge`.
--
-- Verified against Luanti 5.18.1:
--   * core.dir_to_yaw(d) = -atan2(d.x, d.z); policy yaw is the negation.
--   * entity yaw 0 faces +z, +pi/2 faces -x; policy yaw 0 faces +z, + turns +x.
--   * physical entities have no automatic gravity; acceleration is set once.
--   * core.node_dig runs on_dig (Minetest Game removes the node); a game whose
--     nodes have no on_dig needs core.remove_node (handled below).
--   * core.place_node(pos, node_table, placer) takes a node table.
--   * core.safe_file_write replaces an existing destination atomically.
--
-- Block ids are the micro-world's (world.rs): 0 grass/air, 1 tree, 2 stone,
-- 3 water, 4 food bush, 5 crafting table, 6 bedrock/unbreakable.

local MOD = "miniagi_bridge"
local BRIDGE_SUBDIR = "miniagi_bridge"
local TICK = 0.05
local MAX_BATCH = 2
local STEP_WARN = 0.075
local EYE_OFFSET = 1.0           -- ray origin above the feet, below the tree canopy
local JUMP_VELOCITY = 5.2
local GRAVITY = 9.81
local MAX_EVENTS = 24

local function setting(name, default)
    local v = core.settings:get(name)
    if v == nil or v == "" then return default end
    return v
end

local function setting_bool(name, default)
    local v = setting(name, default and "true" or "false")
    return v == "true" or v == "1" or v == "yes"
end

-- v2 real-player observation mode.  Set miniagi_bridge.player_mode=true to
-- observe a connected player instead of spawning the legacy NPC.  The NPC
-- path is untouched when this is false.
local PLAYER_MODE = setting_bool("miniagi_bridge.player_mode", false)
local PLAYER_NAME = setting("miniagi_bridge.player_name", "bot")

-- ---------------------------------------------------------------------------
-- Node -> block id
-- ---------------------------------------------------------------------------
-- LEGACY v1 spawn/compass names.  These are not the source of truth for the
-- 5x5x3 observation or resource reward; `miniagi_agent.nodes.category` is.
-- The spawn search additionally asks for `group:tree`, which is what
-- Mineclonia uses for all mcl_trees:tree_* trunks.
local LEGACY_TREE_NODES = {
    "default:tree", "default:jungletree", "default:acacia_tree",
    "default:aspen_tree", "default:pine_tree",
}
-- Exact food names.  Mineclonia berry bushes and mushrooms do not carry
-- food/eatable groups (live test REPORT.md 211-212), so these must stay exact.
local FOOD_NODES = {
    "default:blueberry_bush_leaves_with_berries",
    "default:apple",
    "flowers:mushroom_brown",
    "mcl_farming:sweet_berry_bush_2",
    "mcl_farming:sweet_berry_bush_3",
    "mcl_mushrooms:mushroom_brown",
}
local FOOD_SET = {}
for _, name in ipairs(FOOD_NODES) do FOOD_SET[name] = true end

-- Only consulted by the default-disabled legacy goal compass.
local GOAL_NODES = {
    [1] = { "group:tree" },
    [2] = { "group:stone", "group:cobble", "mcl_core:stone",
            "mcl_core:cobble", "mcl_core:mossycobble",
            "mcl_core:sandstone", "mcl_core:redsandstone" },
    [3] = FOOD_NODES,
}
local GOAL_NAME = { [0] = "none", [1] = "wood", [2] = "stone", [3] = "survive" }
local GOAL_MAX_TICKS = { [1] = 1200, [2] = 1200, [3] = 1800 }

-- The observation id and the reward resource are deliberately separate.  The
-- semantic palette decides wood/stone; exact food names cover Mineclonia food
-- nodes that have no food/eatable group.  Unknown walkable nodes are logged
-- once and read as ground, never as a free stone mine.
local STONE_CATEGORIES = {
    stone = true, cobble = true, coal_ore = true, iron_ore = true,
    copper_ore = true, gold_ore = true, diamond_ore = true,
}

local function agent_category(name)
    local mod = miniagi_agent
    if mod and mod.nodes then return mod.nodes.category(name) end
    return "other"
end

local unmapped_logged = {}
local function note_unmapped(name)
    if unmapped_logged[name] then return end
    unmapped_logged[name] = true
    if name == "air" or name == "ignore" then return end
    local def = core.registered_nodes and core.registered_nodes[name]
    if def and def.walkable and setting_bool("miniagi.unmapped_log", true) then
        core.log("warning", MOD .. ": unmapped walkable node '" .. name ..
            "' -> other")
    end
end

local function resource_of(name)
    local c = agent_category(name)
    if c == "log" or c == "planks" then return "wood" end
    if STONE_CATEGORIES[c] then return "stone" end
    if FOOD_SET[name] or c == "food" then return "food" end
    local def = core.registered_nodes[name]
    if not def then return nil end
    local g = def.groups or {}
    if g.food or g.eatable or g.food_mushroom then return "food" end
    return nil
end

local function block_of(name)
    if name == "air" or name == "ignore" then return 0 end
    local c = agent_category(name)
    if c == "log" or c == "planks" then return 1 end
    if STONE_CATEGORIES[c] then return 2 end
    if c == "water" or c == "lava" then return 3 end
    if c == "food" then return 4 end
    if c == "crafting_table" then return 5 end
    if c == "bedrock" then return 6 end
    if c == "other" then note_unmapped(name) end
    return 0
end

local function node_block(pos)
    local n = core.get_node_or_nil(pos)
    if not n then return 0 end
    return block_of(n.name)
end

-- ---------------------------------------------------------------------------
-- JSON and atomic files
-- ---------------------------------------------------------------------------
local function encode(v)
    local ok, text = pcall(core.write_json, v)
    if ok and text then return text end
    error(MOD .. ": core.write_json failed")
end

local function decode(text)
    local ok, value = pcall(core.parse_json, text)
    if ok then return value end
    return nil
end

local dir = core.get_worldpath() .. "/" .. BRIDGE_SUBDIR
local state_path = dir .. "/state.json"
local action_path = dir .. "/action.json"
local status_path = dir .. "/status.json"
local player_status_path = dir .. "/bridge.json"
local episodes_path = dir .. "/episodes.jsonl"

core.mkdir(dir)

local function write_atomic(path, text)
    if core.safe_file_write then
        local ok, err = core.safe_file_write(path, text)
        if ok then return true end
        return false, err
    end
    -- Older fallback.  Rename fails on Windows when the destination exists, so
    -- remove it first; a reader may briefly see no file, which every consumer
    -- already treats as "not ready".
    local tmp = path .. ".tmp"
    local f, err = io.open(tmp, "wb")
    if not f then return false, err end
    f:write(text)
    f:close()
    os.remove(path)
    local ok, rerr = os.rename(tmp, path)
    return ok, rerr
end

local function read_json(path)
    local f = io.open(path, "rb")
    if not f then return nil end
    local text = f:read("*a")
    f:close()
    if not text or text == "" then return nil end
    return decode(text)
end

-- ---------------------------------------------------------------------------
-- Geometry
-- ---------------------------------------------------------------------------
local function atan2(y, x)
    if math.atan2 then return math.atan2(y, x) end
    return math.atan(y, x)
end

local function wrap(a)
    while a > math.pi do a = a - 2 * math.pi end
    while a <= -math.pi do a = a + 2 * math.pi end
    return a
end

local function sector(angle)
    local a = angle % (2 * math.pi)
    if a < 0 then a = a + 2 * math.pi end
    return math.floor((a / (2 * math.pi)) * 8 + 0.5) % 8
end

-- Policy convention: yaw 0 faces +z, +yaw turns toward +x.
local function forward(yaw)
    return { x = math.sin(yaw), z = math.cos(yaw) }
end

local function policy_yaw(obj)
    return -(obj:get_yaw() or 0)
end

local function set_policy_yaw(obj, yaw)
    obj:set_yaw(-yaw)
end

local function ray_to(pos, yaw, pitch, reach)
    local dirv = {
        x = math.cos(pitch) * math.sin(yaw),
        y = math.sin(pitch),
        z = math.cos(pitch) * math.cos(yaw),
    }
    local eye = { x = pos.x, y = pos.y + EYE_OFFSET, z = pos.z }
    local to = {
        x = eye.x + dirv.x * reach,
        y = eye.y + dirv.y * reach,
        z = eye.z + dirv.z * reach,
    }
    local ray = core.raycast(eye, to, false, true)
    if not ray then return 0, 0.0, nil, nil end
    while true do
        local point = ray:next()
        if not point then break end
        if point.type == "node" then
            local p = point.under
            local n = core.get_node_or_nil(p)
            return node_block(p),
                vector.distance(eye, point.intersection_point or p),
                p, n and n.name or nil
        end
    end
    return 0, 0.0, nil, nil
end

local function nearest_goal(pos, goal)
    local nodes = GOAL_NODES[goal]
    if not nodes then return 8, 0.0 end
    local r = 20
    local minp = { x = math.floor(pos.x) - r, y = math.floor(pos.y) - 4, z = math.floor(pos.z) - r }
    local maxp = { x = math.floor(pos.x) + r, y = math.floor(pos.y) + 4, z = math.floor(pos.z) + r }
    local found = core.find_nodes_in_area(minp, maxp, nodes)
    local best, bx, bz = nil, 0, 0
    for _, p in ipairs(found or {}) do
        local dx, dz = p.x + 0.5 - pos.x, p.z + 0.5 - pos.z
        local d2 = dx * dx + dz * dz
        if not best or d2 < best then
            best, bx, bz = d2, dx, dz
        end
    end
    if not best then return 8, 0.0 end
    return sector(atan2(bx, bz)), math.sqrt(best)
end

-- ---------------------------------------------------------------------------
-- State serialisation
-- ---------------------------------------------------------------------------
local function int(v, default)
    v = tonumber(v) or default or 0
    return math.max(0, math.floor(v))
end

local function make_state(self)
    local obj = self.object
    local pos = obj:get_pos()
    local yaw = wrap(policy_yaw(obj))
    local vel = obj:get_velocity() or { x = 0, y = 0, z = 0 }
    local body = { x = math.floor(pos.x), y = math.floor(pos.y), z = math.floor(pos.z) }
    local voxels = {}
    for dy = -1, 1 do
        for dz = -2, 2 do
            for dx = -2, 2 do
                voxels[#voxels + 1] = node_block({
                    x = body.x + dx,
                    y = body.y + dy,
                    z = body.z + dz,
                })
            end
        end
    end
    local tgt, tdist, _, tname = ray_to(pos, yaw, self.pitch or 0, 2.5)
    self.last_target_name = tname
    local st = {
        tick = int(self.bridge_tick),
        schema = 2,
        obs_version = 2,
        pos = { pos.x, pos.y, pos.z },
        yaw = yaw,
        pitch = self.pitch or 0,
        vel = { vel.x or 0, vel.y or 0, vel.z or 0 },
        health = self.hp or 20,
        hunger = self.hunger or 20,
        -- The NPC is the v1 regression baseline, not the deployed agent.  Its
        -- hunger and inventory are explicit approximations, never presented as
        -- a real player's mcl_hunger or inventory.
        hunger_model = "npc_approx",
        inventory_model = "legacy_npc_counters",
        inventory = {
            int(self.inv.wood),
            int(self.inv.stone),
            int(self.inv.food),
            int(self.inv.tool),
        },
        hotbar = int(self.hotbar),
        target = int(tgt),
        target_name = tname or "",
        target_dist = tdist,
        voxels = voxels,
        -- frame is reserved and omitted; the Rust side reads it as null.
    }
    -- The scripted compass is off by default: the v2 learning path must not
    -- see goal/goal_dir/goal_dist.  Set miniagi.legacy_goal_compass=true only
    -- when replaying v1 episodes.
    if setting_bool("miniagi.legacy_goal_compass", false) then
        local gdir, gdist
        if self.goal_cache and (self.bridge_tick - self.goal_cache.tick) < 4 then
            gdir, gdist = self.goal_cache.dir, self.goal_cache.dist
        else
            gdir, gdist = nearest_goal(pos, self.goal or 0)
            self.goal_cache = { tick = self.bridge_tick, dir = gdir, dist = gdist }
        end
        st.goal = int(self.goal)
        st.goal_dir = gdir
        st.goal_dist = gdist
    end
    -- 16^3 semantic RLE voxels at 5 Hz.  The runs array is generated here, so
    -- nil means the JSON field is absent rather than an empty observation.
    if self.bridge_tick % 4 == 0 and miniagi_agent and miniagi_agent.voxels then
        local v16 = miniagi_agent.voxels.capture(self.object, 8)
        if v16 then
            v16.tick = self.bridge_tick
            st.vox16 = v16
        end
    end
    return st
end

-- ---------------------------------------------------------------------------
-- Actions
-- ---------------------------------------------------------------------------
local SPEED = { walk = 4.0, sprint = 6.0, sneak = 1.5 }

local function held_item(self)
    return ({ "wood", "stone", "food", "tool" })[(self.hotbar or 0) + 1]
end

local function event(self, kind, text)
    self.events = self.events or {}
    self.events[#self.events + 1] = { t = self.bridge_tick or 0, kind = kind, text = text }
    if #self.events > MAX_EVENTS then table.remove(self.events, 1) end
end

local function do_attack(self)
    local pos = self.object:get_pos()
    local yaw = policy_yaw(self.object)
    local tgt, dist, p, name = ray_to(pos, yaw, self.pitch or 0, 2.5)
    if tgt == 0 or dist <= 0 or not p then return end
    local node = core.get_node_or_nil(p)
    if not node then return end
    local b = block_of(node.name)
    if b == 5 then
        -- Craft at a table: two wood become one tool, like world.rs.
        if (self.inv.wood or 0) >= 2 then
            self.inv.wood = self.inv.wood - 2
            self.inv.tool = (self.inv.tool or 0) + 1
            event(self, "craft", name or "table")
        end
        return
    end
    -- Award by node name/definition group, never by the observation fallback.
    -- A cactus, plank, stair or unknown walkable node is not a stone mine.
    local res = resource_of(node.name)
    if not res or (b ~= 1 and b ~= 2 and b ~= 4) then return end
    local def = core.registered_nodes[node.name]
    local ok
    if core.node_dig and def and def.on_dig then
        ok = core.node_dig(p, node, self.object) ~= false
    else
        -- Games without on_dig (devtest) need the raw removal.  No drops; the
        -- mod's counters are the authoritative inventory for the policy.
        core.remove_node(p)
        ok = true
    end
    if ok then
        if res == "wood" then
            self.inv.wood = (self.inv.wood or 0) + 1
        elseif res == "stone" then
            self.inv.stone = (self.inv.stone or 0) + 1
        else
            self.inv.food = (self.inv.food or 0) + 1
        end
        self.digs = (self.digs or 0) + 1
        self.goal_cache = nil
        event(self, "dig", name or "node")
    end
end

local PLACE_CANDIDATES = {
    wood = { "mcl_trees:tree_oak", "default:tree" },
    stone = { "mcl_core:stone", "default:stone" },
}

local function place_node_name(item)
    for _, name in ipairs(PLACE_CANDIDATES[item] or {}) do
        if core.registered_nodes and core.registered_nodes[name] then
            return name
        end
    end
    return nil
end

local function do_place(self)
    local item = held_item(self)
    local node_name = place_node_name(item)
    if not node_name or (self.inv[item] or 0) <= 0 then return end
    local pos = self.object:get_pos()
    local dirv = forward(policy_yaw(self.object))
    local bx = math.floor(pos.x + dirv.x)
    local bz = math.floor(pos.z + dirv.z)
    local by = math.floor(pos.y)
    -- Prefer the cell in front at body height; if it is occupied (for example
    -- the trunk the NPC just dug from), try the head-height cell and then the
    -- cell behind the NPC.  The micro-world places at the facing cell; the
    -- engine has real collision so a single fixed cell is too brittle.
    local candidates = {
        { x = bx, y = by, z = bz },
        { x = bx, y = by + 1, z = bz },
        { x = bx, y = by - 1, z = bz },
        { x = math.floor(pos.x - dirv.x), y = by, z = math.floor(pos.z - dirv.z) },
    }
    local p
    for _, c in ipairs(candidates) do
        local node = core.get_node_or_nil(c)
        if node and node.name == "air" then p = c break end
    end
    if not p then return end
    -- Deliberately `set_node`, not `core.place_node`: place_node invokes the
    -- node's on_place callback with no pointed thing, and Minetest Game's
    -- rotate_node then indexes a nil direction and aborts the server.  The
    -- mod owns the inventory counter, so the placement is just the world edit.
    core.set_node(p, { name = node_name })
    local after = core.get_node_or_nil(p)
    if after and after.name == node_name then
        self.inv[item] = self.inv[item] - 1
        self.places = (self.places or 0) + 1
        self.goal_cache = nil
        event(self, "place", node_name)
    end
end

local function do_eat(self)
    if (self.inv.food or 0) <= 0 or (self.hunger or 20) >= 20 then return end
    self.inv.food = self.inv.food - 1
    self.hunger = math.min(20, (self.hunger or 20) + 6)
    self.hp = math.min(20, (self.hp or 20) + 2)
    self.eats = (self.eats or 0) + 1
    event(self, "eat", "food " .. tostring(self.inv.food))
end

local function safe_action(self, fn, label)
    local ok, err = pcall(fn, self)
    if not ok then
        core.log("error", MOD .. ": " .. label .. " failed: " .. tostring(err))
        event(self, "error", label .. ": " .. tostring(err))
    end
end

local function apply_action(self, a)
    if not a then return end
    local obj = self.object
    local yaw = policy_yaw(obj)
    local ybin = math.max(0, math.min(8, a.yaw or 4))
    yaw = yaw + (ybin - 4) * (math.pi / 16)
    set_policy_yaw(obj, yaw)
    local pbin = math.max(0, math.min(2, a.pitch or 1))
    self.pitch = (self.pitch or 0) + (pbin - 1) * (math.pi / 12)
    local half = math.pi / 2
    if self.pitch > half then self.pitch = half end
    if self.pitch < -half then self.pitch = -half end
    self.hotbar = math.max(0, math.min(3, a.hotbar or 0))

    local speed = SPEED.walk
    if (a.sneak or 0) ~= 0 then
        speed = SPEED.sneak
    elseif (a.sprint or 0) ~= 0 and (self.hunger or 20) > 2 then
        speed = SPEED.sprint
    end
    local dirv = forward(yaw)
    local mx, mz = 0, 0
    local mv = a.mv or 0
    if mv == 1 then mx, mz = dirv.x, dirv.z
    elseif mv == 2 then mx, mz = -dirv.x, -dirv.z
    elseif mv == 3 then mx, mz = -dirv.z, dirv.x
    elseif mv == 4 then mx, mz = dirv.z, -dirv.x end

    local v = obj:get_velocity() or { x = 0, y = 0, z = 0 }
    local vy = v.y or 0
    if (a.jump or 0) ~= 0 and (self.touching_ground or math.abs(vy) < 0.1) then
        vy = JUMP_VELOCITY
    end
    obj:set_velocity({ x = mx * speed, y = vy, z = mz * speed })

    if (a.attack or 0) ~= 0 then safe_action(self, do_attack, "attack") end
    if (a.place or 0) ~= 0 then safe_action(self, do_place, "place") end
    if (a.eat or 0) ~= 0 then safe_action(self, do_eat, "eat") end

    self.hunger = math.max(0, (self.hunger or 20) - 1 / 80)
    if self.hunger <= 0.001 then
        self.hp = (self.hp or 20) - 1 / 10
    elseif self.hunger >= 18 and (self.hp or 20) < 20 then
        self.hp = math.min(20, (self.hp or 20) + 1 / 40)
    end
    if self.hp > 20 then self.hp = 20 end
    if self.hp <= 0 then
        self.failure = true
        event(self, "death", "respawn at spawn")
        self.hp = 20
        self.hunger = 20
        self.inv = { wood = 0, stone = 0, food = 1, tool = 0 }
        local s = self.spawn_pos or self.object:get_pos()
        if s then
            self.object:set_pos(s)
            set_policy_yaw(self.object, self.spawn_yaw or 0)
        end
        self.object:set_velocity({ x = 0, y = 0, z = 0 })
    end
end

-- ---------------------------------------------------------------------------
-- Status / episode log / HUD
-- ---------------------------------------------------------------------------
local function inventory_counts(self)
    return { int(self.inv.wood), int(self.inv.stone), int(self.inv.food), int(self.inv.tool) }
end

local function episode_success(self)
    local inv = self.inv
    if self.goal == 1 then return (inv.wood or 0) >= 4 end
    if self.goal == 2 then return (inv.stone or 0) >= 4 end
    if self.goal == 3 then
        return self.episode_tick >= (self.max_ticks or 1800)
            and (self.hp or 0) > 0 and (self.hunger or 0) >= 8
    end
    return false
end

local function write_status(self)
    local pos = self.object:get_pos() or { x = 0, y = 0, z = 0 }
    local now = core.get_us_time and core.get_us_time() / 1000000 or os.time()
    local elapsed = math.max(0.001, now - (self.start_us or now))
    local aps = (self.applied_total or 0) / elapsed
    local inv = inventory_counts(self)
    local st = {
        v = 1,
        npc = self.npc_id,
        episode = self.episode or 1,
        task = GOAL_NAME[self.goal] or "none",
        goal = self.goal or 0,
        tick = int(self.bridge_tick),
        episode_tick = int(self.episode_tick),
        max_ticks = self.max_ticks or 1200,
        updated = now,
        pos = { pos.x, pos.y, pos.z },
        yaw = wrap(policy_yaw(self.object)),
        pitch = self.pitch or 0,
        health = self.hp or 20,
        hunger = self.hunger or 20,
        inventory = inv,
        hotbar = int(self.hotbar),
        spawn_pos = self.spawn_pos,
        spawn_tree = self.spawn_tree or false,
        target = int(self.last_target or 0),
        target_name = self.last_target_name or "",
        target_dist = self.last_target_dist or 0,
        last_action = self.last_action,
        actions_per_s = math.floor(aps * 10 + 0.5) / 10,
        chunk_latency_ms = self.last_latency or 0,
        chunks = self.chunks or 0,
        episode_time_s = math.floor((self.episode_tick or 0) * TICK * 10 + 0.5) / 10,
        success = self.success or false,
        failure = self.failure or false,
        done = (self.success or self.failure) or false,
        digs = self.digs or 0,
        places = self.places or 0,
        eats = self.eats or 0,
        action_counts = self.action_counts,
        events = self.events or {},
    }
    local ok, err = write_atomic(status_path, encode(st))
    if not ok and not self.status_warned then
        self.status_warned = true
        core.log("warning", MOD .. ": status write failed: " .. tostring(err))
    end
end

local function append_episode(self)
    if self.episode_logged then return end
    self.episode_logged = true
    local row = {
        take = self.npc_id,
        episode = self.episode or 1,
        task = GOAL_NAME[self.goal] or "none",
        ticks = self.episode_tick or 0,
        quality = (self.success and "good") or (self.failure and "bad") or "untagged",
        success = self.success == true,
        failure = self.failure == true,
        digs = self.digs or 0,
        places = self.places or 0,
        eats = self.eats or 0,
        wood = int(self.inv.wood),
        stone = int(self.inv.stone),
        health = self.hp or 20,
        hunger = self.hunger or 20,
        ended = os.time(),
    }
    local f = io.open(episodes_path, "a")
    if f then
        f:write(encode(row) .. "\n")
        f:close()
    end
    event(self, self.success and "success" or "failure", (GOAL_NAME[self.goal] or "?") ..
        " after " .. tostring(self.episode_tick or 0) .. " ticks")
end

local function hud_for(self, name)
    local player = core.get_player_by_name(name)
    if not player then return end
    local text
    if self and self.object and self.object:get_pos() then
        local inv = inventory_counts(self)
        text = string.format(
            "miniagi NPC [%s]  hp %.1f  hunger %.1f\nwood %d  stone %d  food %d  tool %d  |  t %d  %.1f act/s",
            GOAL_NAME[self.goal] or "?", self.hp or 20, self.hunger or 20,
            inv[1], inv[2], inv[3], inv[4], self.bridge_tick or 0,
            (self.applied_total or 0) / math.max(0.001, (core.get_us_time() / 1e6) - (self.start_us or 0))
        )
    else
        text = "miniagi: no NPC (use /miniagi_spawn wood)"
    end
    if not self.hud_ids then self.hud_ids = {} end
    local id = self.hud_ids[name]
    if id and player:hud_get(id) then
        player:hud_change(id, "text", text)
    else
        self.hud_ids[name] = player:hud_add({
            type = "text",
            position = { x = 0, y = 0 },
            offset = { x = 8, y = 8 },
            alignment = { x = -1, y = 1 },
            text = text,
            number = 0xE6EDF3,
            -- Luanti 5.18 validates both axes even though text uses only x;
            -- a one-field size table aborts the server in hud_add.
            size = { x = 1.0, y = 1.0 },
            z_index = 50,
        })
    end
end

-- ---------------------------------------------------------------------------
-- The 20 Hz loop
-- ---------------------------------------------------------------------------
local function reset_episode(self, goal)
    self.goal = goal
    self.episode = (self.episode or 0) + 1
    self.episode_tick = 0
    self.max_ticks = GOAL_MAX_TICKS[goal] or 1200
    self.success = false
    self.failure = false
    self.done = false
    self.episode_logged = false
    self.digs = 0
    self.places = 0
    self.eats = 0
    self.goal_cache = nil
    self.action_counts = {}
    for h = 1, 10 do
        self.action_counts[h] = {}
        local n = ({ 5, 2, 2, 2, 2, 2, 2, 4, 9, 3 })[h]
        for c = 1, n do self.action_counts[h][c] = 0 end
    end
    event(self, "episode", (GOAL_NAME[goal] or "?") .. " started")
end

local function count_action(self, a)
    local v = { a.mv or 0, a.jump or 0, a.sneak or 0, a.sprint or 0,
                a.attack or 0, a.place or 0, a.eat or 0, a.hotbar or 0,
                a.yaw or 4, a.pitch or 1 }
    for h = 1, 10 do
        local c = (v[h] or 0) + 1
        if self.action_counts[h] and self.action_counts[h][c] then
            self.action_counts[h][c] = self.action_counts[h][c] + 1
        end
    end
    self.applied_total = (self.applied_total or 0) + 1
    self.last_action = a
end

local function bridge_tick(self)
    self.bridge_tick = (self.bridge_tick or 0) + 1
    -- Freeze the episode clock once the episode has an outcome.  The NPC keeps
    -- following the policy in free play, but the dashboard must not report
    -- 2+ minutes for a 60-second wood episode.
    if not (self.success or self.failure) then
        self.episode_tick = (self.episode_tick or 0) + 1
    end

    local applied = nil
    if #self.actions > 0 then
        applied = table.remove(self.actions, 1)
        apply_action(self, applied)
        count_action(self, applied)
    elseif self.pending_seq then
        local answer = read_json(action_path)
        if answer and answer.seq == self.pending_seq
                and answer.npc == self.pending_npc
                and type(answer.chunk) == "table" and #answer.chunk > 0 then
            self.pending_seq = nil
            self.pending_npc = nil
            self.pending_age = 0
            self.last_latency = answer.latency_ms or 0
            self.chunks = (self.chunks or 0) + 1
            self.actions = answer.chunk
            applied = table.remove(self.actions, 1)
            apply_action(self, applied)
            count_action(self, applied)
        else
            self.pending_age = (self.pending_age or 0) + 1
            if self.pending_age > 40 then
                core.log("warning", MOD .. ": brain did not answer seq " ..
                    tostring(self.pending_seq) .. "; re-requesting")
                self.pending_seq = nil
                self.pending_npc = nil
                self.pending_age = 0
            end
        end
    end

    local request = false
    if #self.actions == 0 and not self.pending_seq then
        self.seq = (self.seq or 0) + 1
        self.pending_seq = self.seq
        self.pending_age = 0
        self.pending_npc = self.npc_id
        request = true
    end

    local st = make_state(self)
    self.last_target = st.target
    self.last_target_dist = st.target_dist
    local req = {
        version = 1,
        seq = self.seq or 0,
        npc = self.npc_id or "npc@0",
        server_tick = self.bridge_tick,
        request = request,
        state = st,
    }
    local ok, err = write_atomic(state_path, encode(req))
    if not ok and not self.state_warned then
        self.state_warned = true
        core.log("error", MOD .. ": state write failed: " .. tostring(err))
    end

    -- Episode outcome and status.  The status file is 10 Hz; the state file is
    -- the 20 Hz contract.
    if not self.success and not self.failure and episode_success(self) then
        self.success = true
        event(self, "success", GOAL_NAME[self.goal] or "?")
    elseif not self.success and not self.failure and (self.episode_tick >= self.max_ticks) then
        self.failure = true
        event(self, "timeout", GOAL_NAME[self.goal] or "?")
    end
    if (self.success or self.failure) then append_episode(self) end
    if self.bridge_tick % 2 == 0 then write_status(self) end
    if self.bridge_tick % 20 == 0 then
        for _, player in ipairs(core.get_connected_players()) do
            hud_for(self, player:get_player_name())
        end
    end
end

-- ---------------------------------------------------------------------------
-- Entity
-- ---------------------------------------------------------------------------
-- ---------------------------------------------------------------------------
-- Terrain-aware spawn
-- ---------------------------------------------------------------------------
-- The normal world is v7, not a flat arena.  `miniagi.npc_spawn` remains an
-- explicit override (the test arena sets it).  Otherwise:
--   1. emerge one column from y=-16..320 for a real local height hint;
--   2. emerge a 65x65 band around that hint (wider on retries);
--   3. prefer a natural tree, stand 2..4 blocks from the trunk on the same
--      ground level, require a 3x3 height spread <= 1 and open sky;
--   4. fall back to verified open ground, never an unverified spawn level.
-- Ground is decided by node definitions/groups, not name substrings.
local SPAWN_SEARCH_R = 32
local SPAWN_Y_MIN = -16
local SPAWN_Y_MAX = 320
local SPAWN_BAND_BELOW = 32
local SPAWN_BAND_ABOVE = 96
local SPAWN_RETRY_TOP = 192
local SPAWN_CLEAR_RADIUS = 1
local spawn = nil
local spawn_yaw = 0
local spawn_tree = false
local spawn_resolved = false

-- `group:tree` is the Mineclonia-native filter; keep the legacy names for
-- Minetest Game and for worlds that still contain old default:* nodes.
local TREE = {}
for _, name in ipairs(LEGACY_TREE_NODES) do TREE[name] = true end
local TREE_FILTER = { "group:tree" }
for _, name in ipairs(LEGACY_TREE_NODES) do TREE_FILTER[#TREE_FILTER + 1] = name end

local function is_tree_node(name)
    if TREE[name] then return true end
    if type(core.get_item_group) == "function" then
        local ok, value = pcall(core.get_item_group, name, "tree")
        if ok and tonumber(value) and tonumber(value) > 0 then return true end
    end
    return false
end

local function parse_spawn_override()
    local raw = setting("miniagi.npc_spawn", "")
    if raw == "" then return nil end
    local x, y, z = raw:match("([^,]+),([^,]+),([^,]+)")
    local px, py, pz = tonumber(x), tonumber(y), tonumber(z)
    if px and py and pz then
        return { x = px, y = py, z = pz }
    end
    core.log("warning", MOD .. ": invalid miniagi.npc_spawn '" .. raw .. "', using terrain search")
    return nil
end

local function node_name(pos)
    local n = core.get_node_or_nil(pos)
    return n and n.name or nil
end

local function node_def(name)
    return name and core.registered_nodes[name] or nil
end

local function is_liquid(name)
    local def = node_def(name)
    return def and def.liquidtype and def.liquidtype ~= "none"
end

-- A cell the NPC can occupy: air, or a non-colliding decoration.  Solid
-- nodes, liquids and tree parts are rejected.
local function cell_clear(name)
    if name == "air" then return true end
    if not name or name == "ignore" then return false end
    local def = node_def(name)
    if not def or def.walkable then return false end
    if def.liquidtype and def.liquidtype ~= "none" then return false end
    local g = def.groups or {}
    if g.tree or g.leaves or g.sapling or g.flower or g.flora
        or g.cactus or g.bush then
        return false
    end
    return true
end

-- Standing ground, decided by the node definition.  This accepts
-- default:dirt_with_grass (walkable soil), snow, ice, sand and clay, while
-- rejecting liquids, tree parts, leaves, plants and cacti.  The old substring
-- check rejected dirt_with_grass and could accept pine needles.
local function solid_ground(name)
    if not name or name == "air" or name == "ignore" then return false end
    local def = node_def(name)
    if not def or not def.walkable then return false end
    if def.liquidtype and def.liquidtype ~= "none" then return false end
    if def.drawtype == "airlike" or def.drawtype == "liquid"
        or def.drawtype == "flowingliquid" or def.drawtype == "plantlike"
        or def.drawtype == "plantlike_rooted" then
        return false
    end
    local g = def.groups or {}
    if g.tree or g.leaves or g.sapling or g.flower or g.flora
        or g.cactus or g.bush or g.plant then
        return false
    end
    return true
end

-- Highest standing ground at (x,z) with two clear cells above.  With a hint a
-- small band is scanned; without one the full 320..-16 column is scanned,
-- which is reserved for the single height-hint column and tiny open fallbacks.
local function surface_at(x, z, hint)
    local top, bottom
    if hint then
        top = math.min(SPAWN_Y_MAX, hint + 10)
        bottom = math.max(SPAWN_Y_MIN, hint - 10)
    else
        top = SPAWN_Y_MAX
        bottom = SPAWN_Y_MIN
    end
    for y = top, bottom, -1 do
        local g = node_name({ x = x, y = y, z = z })
        if g and solid_ground(g) then
            local a = node_name({ x = x, y = y + 1, z = z })
            local b = node_name({ x = x, y = y + 2, z = z })
            if cell_clear(a) and cell_clear(b) then
                return y
            end
        end
    end
    return nil
end

local function column_top(x, z)
    for y = SPAWN_Y_MAX, SPAWN_Y_MIN, -1 do
        local n = node_name({ x = x, y = y, z = z })
        if n and n ~= "air" and n ~= "ignore" then return y end
    end
    return nil
end

-- Ground height for the 3x3 spread test.  Unlike surface_at this does not
-- require clear cells above, so a neighbouring trunk or canopy column still
-- reports the ground under it.  Liquid is rejected separately in
-- validate_position.
local function ground_at(x, z, hint)
    local top = math.min(SPAWN_Y_MAX, hint + 10)
    local bottom = math.max(SPAWN_Y_MIN, hint - 10)
    for y = top, bottom, -1 do
        local g = node_name({ x = x, y = y, z = z })
        if g and solid_ground(g) then return y end
    end
    return nil
end

local function tree_base(p)
    local y = p.y
    while y - 1 >= SPAWN_Y_MIN do
        local below = node_name({ x = p.x, y = y - 1, z = p.z })
        if not below or not is_tree_node(below) then break end
        y = y - 1
    end
    return y
end

-- A safe spawn needs: 3x3 ground within one node of the centre, clear feet and
-- head cells, no trunk/leaves directly overhead, and a clear vertical line to
-- the sky.  The 3x3 test rejects cliffs and holes; the sky test rejects caves,
-- overhangs and a canopy directly above the NPC.
local function validate_position(sx, sz, gy)
    local min_y, max_y = gy, gy
    for dx = -SPAWN_CLEAR_RADIUS, SPAWN_CLEAR_RADIUS do
        for dz = -SPAWN_CLEAR_RADIUS, SPAWN_CLEAR_RADIUS do
            local x, z = sx + dx, sz + dz
            local y = ground_at(x, z, gy)
            if not y then return false, "neighbor" end
            if y < min_y then min_y = y end
            if y > max_y then max_y = y end
            -- The 3x3 must not be at the edge of water/lava, even if the
            -- ground under it happens to be nearly level.
            if is_liquid(node_name({ x = x, y = gy + 1, z = z }))
                or is_liquid(node_name({ x = x, y = gy + 2, z = z })) then
                return false, "liquid"
            end
        end
    end
    if max_y - min_y > 1 then return false, "spread" end

    local feet_y = gy + 1
    local feet = node_name({ x = sx, y = feet_y, z = sz })
    local head = node_name({ x = sx, y = feet_y + 1, z = sz })
    -- The NPC is committed at gy + 1.5 (0.5 above the surface).  Gravity
    -- settles the live origin to gy + 1.0; character.b3d has its origin at the
    -- feet, so the model stands on the surface.  At the commit anchor the
    -- collision box (min -0.5, height 1.8) covers gy + 1.0 .. gy + 2.8; after
    -- settling it covers gy + 0.5 .. gy + 2.3, i.e. its bottom is half a node
    -- into the support (measured engine behaviour).  Both cells under the
    -- model must be actual air, not merely non-colliding decorations; the 3x3
    -- neighbours may contain grass.
    if feet ~= "air" then return false, "feet" end
    if head ~= "air" then return false, "head" end

    for y = feet_y + 2, feet_y + 8 do
        local n = node_name({ x = sx, y = y, z = sz })
        if n and n ~= "air" then
            local def = node_def(n)
            local g = def and def.groups or {}
            if (def and def.walkable) or g.leaves or g.tree then
                return false, "canopy"
            end
        end
    end

    if core.line_of_sight then
        local eye = { x = sx + 0.5, y = feet_y + 0.5, z = sz + 0.5 }
        local sky = { x = sx + 0.5, y = feet_y + 48, z = sz + 0.5 }
        if not core.line_of_sight(eye, sky) then return false, "sky" end
    end
    return true
end

local function find_tree_spawn(y0, y1)
    local minp = { x = -SPAWN_SEARCH_R, y = y0, z = -SPAWN_SEARCH_R }
    local maxp = { x = SPAWN_SEARCH_R, y = y1, z = SPAWN_SEARCH_R }
    local found = core.find_nodes_in_area(minp, maxp, TREE_FILTER)
    core.log("action", string.format(
        "%s: spawn search found %d tree nodes in %dx%dx%d",
        MOD, #(found or {}), 2 * SPAWN_SEARCH_R + 1,
        y1 - y0 + 1, 2 * SPAWN_SEARCH_R + 1))
    local best, best_score
    local rejects = {}
    for _, p in ipairs(found or {}) do
        -- Avoid trees on the edge of the emerged area: their neighbour
        -- columns may not be loaded, and the canopy is denser there.
        if math.abs(p.x) <= SPAWN_SEARCH_R - 4 and math.abs(p.z) <= SPAWN_SEARCH_R - 4 then
            local base = tree_base(p)
            local gy = base - 1
            local g = node_name({ x = p.x, y = gy, z = p.z })
            if gy >= y0 and gy <= y1 and g and solid_ground(g) then
                -- Any offset whose Euclidean distance is 2..4 blocks.  A
                -- four-ray search misses the flat spot on hilly terrain; the
                -- distance contract is Euclidean, not Chebyshev.
                for dx = -4, 4 do
                    for dz = -4, 4 do
                        local d2 = dx * dx + dz * dz
                        if d2 >= 4 and d2 <= 16 then
                            local sx = p.x + dx
                            local sz = p.z + dz
                            if math.abs(sx) <= SPAWN_SEARCH_R - 2 and
                                math.abs(sz) <= SPAWN_SEARCH_R - 2 then
                                local ok, why = validate_position(sx, sz, gy)
                                if ok then
                                    local dist = math.sqrt(d2)
                                    local origin_dist = sx * sx + sz * sz
                                    local score = (dist - 2) * 100000 + origin_dist
                                    if not best or score < best_score then
                                        best_score = score
                                        best = {
                                            pos = { x = sx + 0.5, y = gy + 1.5, z = sz + 0.5 },
                                            yaw = atan2(p.x - sx, p.z - sz),
                                            tree = { x = p.x, y = base, z = p.z },
                                        }
                                    end
                                else
                                    rejects[why] = (rejects[why] or 0) + 1
                                end
                            end
                        end
                    end
                end
            end
        end
    end
    local parts = {}
    for _, key in ipairs({ "neighbor", "spread", "liquid", "feet", "head", "canopy", "sky" }) do
        if rejects[key] then parts[#parts + 1] = key .. "=" .. rejects[key] end
    end
    core.log("action", MOD .. ": tree candidate rejects" ..
        (#parts > 0 and (": " .. table.concat(parts, " ")) or ": none"))
    return best
end

local function find_open_spawn(y0, y1, hint)
    for r = 0, SPAWN_SEARCH_R do
        for dx = -r, r do
            for dz = -r, r do
                if math.max(math.abs(dx), math.abs(dz)) == r then
                    local h = hint
                    if core.get_spawn_level then
                        h = core.get_spawn_level(dx, dz) or hint
                    end
                    local y = surface_at(dx, dz, h)
                    if y and y >= y0 and y <= y1 and validate_position(dx, dz, y) then
                        return { pos = { x = dx + 0.5, y = y + 1.5, z = dz + 0.5 }, yaw = 0 }
                    end
                end
            end
        end
    end
    return nil
end

local function forceload_spawn(pos)
    local px, pz = math.floor(pos.x), math.floor(pos.z)
    local py = math.floor(pos.y)
    for dy = -16, 16, 16 do
        for dz = -16, 16, 16 do
            for dx = -16, 16, 16 do
                -- Transient: the spawn is recomputed on every server start, so
                -- do not persist force_loaded.txt in a user's normal world.
                core.forceload_block({ x = px + dx, y = py + dy, z = pz + dz }, true)
            end
        end
    end
end

local function check_override(pos)
    local fx, fz = math.floor(pos.x), math.floor(pos.z)
    local feet_y = math.floor(pos.y - 0.5)
    local feet = node_name({ x = fx, y = feet_y, z = fz })
    local head = node_name({ x = fx, y = feet_y + 1, z = fz })
    local below = node_name({ x = fx, y = feet_y - 1, z = fz })
    if feet ~= "air" or head ~= "air" or not solid_ground(below) then
        core.log("warning", string.format(
            "%s: miniagi.npc_spawn %s is not clean (feet=%s head=%s below=%s)",
            MOD, core.pos_to_string(pos), tostring(feet), tostring(head), tostring(below)))
    end
end

local function commit_spawn(found, callback)
    spawn = found.pos
    spawn_yaw = found.yaw or 0
    spawn_tree = found.tree ~= nil
    spawn_resolved = true
    forceload_spawn(spawn)
    if found.tree then
        core.log("action", string.format(
            "%s: spawn %s beside tree %s, yaw %.2f",
            MOD, core.pos_to_string(spawn), core.pos_to_string(found.tree), spawn_yaw))
    else
        core.log("action", MOD .. ": spawn " .. core.pos_to_string(spawn) ..
            " (no tree candidate; verified open ground)")
    end
    callback(spawn, spawn_yaw)
end

local begin_spawn_search

local function search_band(callback, attempt, y0, y1)
    core.emerge_area(
        { x = -SPAWN_SEARCH_R, y = y0, z = -SPAWN_SEARCH_R },
        { x = SPAWN_SEARCH_R, y = y1, z = SPAWN_SEARCH_R },
        function(blockpos, action, remaining)
            if remaining and remaining > 0 then return end
            local found = find_tree_spawn(y0, y1)
            if not found then
                local hint = column_top(0, 0) or math.floor((y0 + y1) / 2)
                found = find_open_spawn(y0, y1, hint)
            end
            if not found and attempt >= 2 and core.get_spawn_level then
                -- Never accept this alone: verify the column, 3x3 spread and
                -- sky before using the engine's player-spawn hint.
                local feet = core.get_spawn_level(0, 0)
                if feet then
                    local gy = feet - 1
                    local g = node_name({ x = 0, y = gy, z = 0 })
                    if g and solid_ground(g) and validate_position(0, 0, gy) then
                        found = { pos = { x = 0.5, y = gy + 1.5, z = 0.5 }, yaw = 0 }
                    end
                end
            end
            if not found then
                if attempt < 4 then
                    core.log("warning", MOD .. ": no safe spawn yet, retrying (" .. attempt .. ")")
                    core.after(2.0, function() begin_spawn_search(callback, attempt + 1) end)
                else
                    core.log("error", MOD .. ": could not find a safe spawn after " .. attempt .. " tries")
                end
                return
            end
            commit_spawn(found, callback)
        end
    )
end

begin_spawn_search = function(callback, attempt)
    attempt = attempt or 1
    local override = parse_spawn_override()
    if override then
        spawn = override
        spawn_yaw = 0
        spawn_resolved = true
        check_override(spawn)
        forceload_spawn(spawn)
        core.log("action", MOD .. ": using explicit npc spawn " .. core.pos_to_string(spawn))
        callback(spawn, 0)
        return
    end

    if attempt == 1 then
        -- A single tall column is cheap and gives a real local height, unlike
        -- a fixed y ceiling.  get_spawn_level is only a fallback hint because
        -- it returns nil on most v7 hills and mountains.
        core.emerge_area(
            { x = 0, y = SPAWN_Y_MIN, z = 0 },
            { x = 0, y = SPAWN_Y_MAX, z = 0 },
            function(blockpos, action, remaining)
                if remaining and remaining > 0 then return end
                local top = column_top(0, 0) or 48
                local y0 = math.max(SPAWN_Y_MIN, top - SPAWN_BAND_BELOW)
                local y1 = math.min(SPAWN_Y_MAX, top + SPAWN_BAND_ABOVE)
                core.log("action", string.format(
                    "%s: spawn height hint %d, searching y %d..%d", MOD, top, y0, y1))
                search_band(callback, attempt, y0, y1)
            end
        )
        return
    end

    local y0, y1
    if attempt == 2 then
        y0, y1 = SPAWN_Y_MIN, SPAWN_RETRY_TOP
    else
        y0, y1 = SPAWN_Y_MIN, SPAWN_Y_MAX
    end
    core.log("action", string.format(
        "%s: retrying spawn in y %d..%d", MOD, y0, y1))
    search_band(callback, attempt, y0, y1)
end


-- Mineclonia does not ship character.b3d (live test REPORT.md 339-361).  Use
-- its player model when that file exists; otherwise use a cube instead of
-- registering a mesh the client cannot load.
local function npc_visual()
    local armor = core.get_modpath and core.get_modpath("mcl_armor")
    if armor then
        local path = armor .. "/models/mcl_armor_character.b3d"
        local iolib = rawget(_G, "io")
        if iolib and type(iolib.open) == "function" then
            local ok, file = pcall(iolib.open, path, "rb")
            if ok and file then
                file:close()
                return {
                    visual = "mesh", mesh = "mcl_armor_character.b3d",
                    textures = { "character.png" },
                    visual_size = { x = 1.0, y = 1.0, z = 1.0 },
                }
            end
        end
    end
    if core.get_modpath and core.get_modpath("default") then
        return {
            visual = "mesh", mesh = "character.b3d",
            textures = { "character.png" },
            visual_size = { x = 1.0, y = 1.0, z = 1.0 },
        }
    end
    return {
        visual = "cube", textures = { "character.png" },
        visual_size = { x = 0.6, y = 1.8, z = 0.6 },
    }
end
local NPC_VISUAL = npc_visual()

local npc_def = {
    initial_properties = {
        physical = true,
        collide_with_objects = true,
        collisionbox = { -0.3, -0.5, -0.3, 0.3, 1.3, 0.3 },
        selectionbox = { -0.35, -0.5, -0.35, 0.35, 1.3, 0.35 },
        visual = NPC_VISUAL.visual,
        mesh = NPC_VISUAL.mesh,
        textures = NPC_VISUAL.textures,
        visual_size = NPC_VISUAL.visual_size,
        stepheight = 0.6,
        makes_footstep_sound = false,
        nametag = "miniagi",
        nametag_color = "#66CCFF",
        static_save = true,
        hp_max = 20,
        pointable = true,
        glow = 0,
    },
    hp = 16,
    hunger = 14,
    inv = { wood = 0, stone = 0, food = 1, tool = 0 },
    hotbar = 0,
    goal = 1,
    pitch = 0,
    actions = {},
    seq = 0,
    bridge_tick = 0,
    episode_tick = 0,
    episode = 0,
    max_ticks = 1200,
    acc = 0,
    npc_name = "npc",
    bridge_id = nil,
    events = {},
    action_counts = {},
    applied_total = 0,
    chunks = 0,
    digs = 0,
    places = 0,
    eats = 0,
    touching_ground = false,

    on_activate = function(self, staticdata)
        core.mkdir(dir)
        if staticdata and staticdata ~= "" then
            local d = decode(staticdata)
            if type(d) == "table" then
                self.hp = d.hp or self.hp
                self.hunger = d.hunger or self.hunger
                self.inv = d.inv or self.inv
                self.hotbar = d.hotbar or self.hotbar
                self.goal = d.goal or self.goal
                self.pitch = d.pitch or self.pitch
                self.npc_name = d.npc_name or self.npc_name
                self.bridge_id = d.bridge_id or self.bridge_id
                self.bridge_tick = d.bridge_tick or 0
                self.episode_tick = d.episode_tick or 0
                self.episode = d.episode or 0
                self.seq = d.seq or 0
                self.spawn_pos = d.spawn_pos
                self.spawn_yaw = d.spawn_yaw
                self.spawn_tree = d.spawn_tree or false
            end
        end
        if not self.bridge_id then
            self.bridge_id = tostring(os.time()) .. "-" .. tostring(math.random(1000000))
        end
        self.npc_id = (self.npc_name or "npc") .. "@" .. self.bridge_id
        self.inv = self.inv or { wood = 0, stone = 0, food = 1, tool = 0 }
        self.hp = self.hp or tonumber(setting("miniagi.npc_hp", "16"))
        self.hunger = self.hunger or tonumber(setting("miniagi.npc_hunger", "14"))
        self.actions = self.actions or {}
        self.events = self.events or {}
        self.spawn_pos = self.spawn_pos or self.object:get_pos()
        self.spawn_yaw = self.spawn_yaw or 0
        self.start_us = core.get_us_time and core.get_us_time() / 1000000 or os.time()
        if not self.action_counts or #self.action_counts == 0 then
            reset_episode(self, self.goal or 1)
        end
        self.object:set_acceleration({ x = 0, y = -GRAVITY, z = 0 })
        self.object:set_armor_groups({ immortal = 1 })
        self.object:set_properties({ nametag = "miniagi " .. (GOAL_NAME[self.goal] or ""),
                                     nametag_color = "#66CCFF" })
        if not PLAYER_MODE then
            event(self, "spawn", self.npc_id)
            write_status(self)
            core.log("action", MOD .. ": npc activated " .. self.npc_id ..
                " pos=" .. core.pos_to_string(self.object:get_pos()))
        end
    end,

    get_staticdata = function(self)
        return encode({
            hp = self.hp, hunger = self.hunger, inv = self.inv,
            hotbar = self.hotbar, goal = self.goal, pitch = self.pitch,
            npc_name = self.npc_name, bridge_id = self.bridge_id,
            bridge_tick = self.bridge_tick, episode_tick = self.episode_tick,
            episode = self.episode, seq = self.seq,
            spawn_pos = self.spawn_pos, spawn_yaw = self.spawn_yaw,
            spawn_tree = self.spawn_tree or false,
        })
    end,

    on_step = function(self, dtime, moveresult)
        if PLAYER_MODE then return end
        if moveresult and moveresult.touching_ground ~= nil then
            self.touching_ground = moveresult.touching_ground
        end
        if dtime > STEP_WARN and (self.bridge_tick or 0) % 40 == 0 then
            core.log("warning", string.format(
                "%s: server step %.3f s is slower than the 20 Hz contract " ..
                "(set dedicated_server_step = 0.05)", MOD, dtime))
        end
        self.acc = (self.acc or 0) + dtime
        local budget = MAX_BATCH
        while self.acc >= TICK and budget > 0 do
            self.acc = self.acc - TICK
            bridge_tick(self)
            budget = budget - 1
        end
        if self.acc >= TICK then self.acc = 0 end
    end,
}

core.register_entity(MOD .. ":npc", npc_def)

-- ---------------------------------------------------------------------------
-- Commands
-- ---------------------------------------------------------------------------
local function nearest_npc(pos, radius)
    local best, bd
    for _, obj in ipairs(core.get_objects_inside_radius(pos, radius)) do
        local ent = obj:get_luaentity()
        if ent and ent.name == MOD .. ":npc" then
            local d = vector.distance(obj:get_pos(), pos)
            if not bd or d < bd then best, bd = ent, d end
        end
    end
    return best, bd
end

-- Map of the last NPC spawned by each player, used by /miniagi_goal.
local ents = {}

core.register_chatcommand("miniagi_spawn", {
    params = "[wood|stone|survive]",
    description = "Spawn a miniagi NPC with a goal",
    func = function(name, param)
        local player = core.get_player_by_name(name)
        if not player then return false, "no player" end
        local goal = ({ wood = 1, stone = 2, survive = 3 })[param:lower()] or 1
        local pos = player:get_pos()
        local dirv = player:get_look_dir()
        local at = { x = pos.x + dirv.x * 2, y = pos.y + 0.2, z = pos.z + dirv.z * 2 }
        local obj = core.add_entity(at, MOD .. ":npc")
        if not obj then return false, "add_entity failed; is the area loaded?" end
        local ent = obj:get_luaentity()
        if ent then
            ent.npc_name = name .. "-npc"
            ent.npc_id = ent.npc_name .. "@" .. tostring(ent.bridge_id or os.time())
            ent.spawn_pos = at
            reset_episode(ent, goal)
            ents[name] = ent
        end
        return true, "spawned " .. (GOAL_NAME[goal] or "?")
    end,
})

core.register_chatcommand("miniagi_goal", {
    params = "wood|stone|survive",
    description = "Set the goal of the nearest miniagi NPC",
    func = function(name, param)
        local player = core.get_player_by_name(name)
        if not player then return false, "no player" end
        local goal = ({ wood = 1, stone = 2, survive = 3 })[param:lower()]
        if not goal then return false, "goal must be wood, stone or survive" end
        local ent = nearest_npc(player:get_pos(), 24) or ents[name]
        if not ent then return false, "no npc within 24 blocks" end
        ent.actions = {}
        reset_episode(ent, goal)
        ent.object:set_properties({ nametag = "miniagi " .. GOAL_NAME[goal],
                                    nametag_color = "#66CCFF" })
        return true, "goal " .. param
    end,
})

core.register_chatcommand("miniagi_status", {
    params = "",
    description = "Print the nearest miniagi NPC status",
    func = function(name, param)
        local player = core.get_player_by_name(name)
        if not player then return false, "no player" end
        local ent = nearest_npc(player:get_pos(), 32)
        if not ent then return false, "no npc within 32 blocks" end
        local inv = inventory_counts(ent)
        return true, string.format(
            "%s [%s] hp %.1f hunger %.1f | wood %d stone %d food %d tool %d | tick %d ep %d | digs %d places %d eats %d | %s",
            ent.npc_id, GOAL_NAME[ent.goal] or "?", ent.hp or 20, ent.hunger or 20,
            inv[1], inv[2], inv[3], inv[4], ent.bridge_tick or 0, ent.episode_tick or 0,
            ent.digs or 0, ent.places or 0, ent.eats or 0,
            ent.success and "SUCCESS" or (ent.failure and "FAILED" or "running")
        )
    end,
})

core.register_on_joinplayer(function(player)
    if PLAYER_MODE then return end
    local name = player:get_player_name()
    core.after(1.0, function()
        local p = player:get_pos()
        if not p then return end
        local ent = nearest_npc(p, 32)
        if ent then hud_for(ent, name) end
    end)
end)

-- ---------------------------------------------------------------------------
-- v2 real-player observation mode
-- ---------------------------------------------------------------------------
-- state.json is a top-level player state (no v1 request envelope, no actions).
-- The injector drives the real client; this bridge only observes it.
local JSON_NULL = {}   -- core.write_json serialises an empty table as null
local PLAYER_TICK = 0
local VOX16_TICK = 0
local PLAYER_ACC = 0
local PLAYER_LAST_CONNECTED = nil
local PLAYER_ERRORS = {}
local PLAYER_META = nil
local PLAYER_META_OK = false
local PLAYER_REACH = 4.5

-- v2 eye: low-resolution first-person semantic render.  This is perspective,
-- not an omniscient cube.  The centre cell is forced to the exact look vector
-- so the crosshair target and the rendered centre always describe the same hit.
local VIEW_W = 48
local VIEW_H = 27
local VIEW_FOV_X = 120
local VIEW_FOV_Y = 90
local VIEW_RANGE = 64
local VIEW_CENTER_X = math.floor((VIEW_W + 1) / 2)   -- 1-based; 24 for 48
local VIEW_CENTER_Y = math.floor((VIEW_H + 1) / 2)   -- 1-based; 14 for 27
local VIEW_TAN_X = math.tan(math.rad(VIEW_FOV_X / 2))
local VIEW_TAN_Y = math.tan(math.rad(VIEW_FOV_Y / 2))
local VIEW_TICK = 0
local VIEW_FRAMES = 0
local VIEW_MS_TOTAL = 0
local VIEW_MS_MAX = 0
local VIEW_LAST_MS = 0
local VIEW_LAST_BYTES = 0

local function player_error(text)
    PLAYER_ERRORS[#PLAYER_ERRORS + 1] = text
    if #PLAYER_ERRORS > 8 then table.remove(PLAYER_ERRORS, 1) end
end

local function stack_table(stack)
    if not stack then return JSON_NULL end
    local ok, empty = pcall(function() return stack:is_empty() end)
    if not ok or empty then return JSON_NULL end
    local name = stack:get_name()
    local count = stack:get_count()
    local wear = 0
    if stack.get_wear then
        local wok, value = pcall(function() return stack:get_wear() end)
        if wok and tonumber(value) then wear = tonumber(value) end
    end
    return { name = name, count = count, wear = wear }
end

local function inv_list_json(inv, list, fallback_size, fallback_width)
    local size, width = 0, fallback_width or 0
    if inv then
        local ok, value = pcall(function() return inv:get_size(list) end)
        if ok and tonumber(value) then size = tonumber(value) end
        local wok, wvalue = pcall(function() return inv:get_width(list) end)
        if wok and tonumber(wvalue) then width = tonumber(wvalue) end
        if size == 0 and fallback_size then
            size = fallback_size
            width = fallback_width or width
        end
        local items = {}
        for i = 1, size do
            local sok, stack = pcall(function() return inv:get_stack(list, i) end)
            items[i] = sok and stack_table(stack) or JSON_NULL
        end
        return { size = size, width = width, items = items }
    end
    size = fallback_size or 0
    width = fallback_width or width
    local items = {}
    for i = 1, size do items[i] = JSON_NULL end
    return { size = size, width = width, items = items }
end

local function player_meta(player)
    if PLAYER_META_OK and PLAYER_META then return PLAYER_META end
    PLAYER_META_OK = false
    PLAYER_META = nil
    if player and player.get_meta then
        local ok, meta = pcall(function() return player:get_meta() end)
        if ok and meta then
            PLAYER_META_OK = true
            PLAYER_META = meta
        end
    end
    return PLAYER_META
end

local function meta_number(meta, key)
    if not meta then return nil end
    local ok, value = pcall(function() return tonumber(meta:get_string(key)) end)
    if ok then return value end
    return nil
end

local function call_optional(fn, ...)
    if type(fn) ~= "function" then return nil end
    local ok, value = pcall(fn, ...)
    if ok then return value end
    return nil
end

local function read_hunger(player, meta)
    local mod = rawget(_G, "mcl_hunger")
    local out = {
        hunger = JSON_NULL, food = JSON_NULL, saturation = JSON_NULL,
        exhaustion = JSON_NULL, hunger_model = "inactive",
    }
    if type(mod) ~= "table" or not mod.active then return out end
    local value = call_optional(mod.get_hunger, player)
    if value == nil then return out end
    out.hunger_model = "mcl_hunger"
    out.hunger = tonumber(value) or value
    out.food = out.hunger
    out.saturation = tonumber(call_optional(mod.get_saturation, player))
        or meta_number(meta, "mcl_hunger:saturation") or JSON_NULL
    out.exhaustion = tonumber(call_optional(mod.get_exhaustion, player))
        or meta_number(meta, "mcl_hunger:exhaustion") or JSON_NULL
    return out
end

local function read_xp(player)
    local mod = rawget(_G, "mcl_experience")
    local value = type(mod) == "table" and call_optional(mod.get_xp, player)
    if value == nil then return JSON_NULL end
    return tonumber(value) or value
end

local function read_gamemode(player)
    local mod = rawget(_G, "mcl_gamemode")
    local value = type(mod) == "table"
        and call_optional(mod.get_gamemode, player)
    if value == nil then return JSON_NULL end
    return tostring(value)
end

local function read_dimension(pos)
    local mod = rawget(_G, "mcl_worlds")
    local value = type(mod) == "table"
        and call_optional(mod.pos_to_dimension, pos)
    if value == nil then return JSON_NULL end
    return tostring(value)
end

local function is_liquid_category(name)
    if not name then return false end
    local mod = miniagi_agent
    local c = mod and mod.nodes and mod.nodes.category(name) or "other"
    return c == "water" or c == "lava"
end

local function player_flags(player, pos, vel, controls, hp, name)
    local below = core.get_node_or_nil({
        x = math.floor(pos.x), y = math.floor(pos.y) - 1,
        z = math.floor(pos.z),
    })
    local feet = core.get_node_or_nil({
        x = math.floor(pos.x), y = math.floor(pos.y), z = math.floor(pos.z),
    })
    local on_ground = false
    if below and below.name ~= "air" and below.name ~= "ignore" then
        local def = core.registered_nodes and core.registered_nodes[below.name]
        on_ground = (def and def.walkable and math.abs(vel.y or 0) < 0.1) or false
    end
    local sleeping = false
    local meta = player_meta(player)
    if meta then
        local s = meta:get_string("mcl_beds:sleeping")
        sleeping = s == "true" or s == "1"
    end
    local privs = core.get_player_privs and core.get_player_privs(name) or {}
    return {
        on_ground = on_ground,
        in_water = is_liquid_category(feet and feet.name) and
            (miniagi_agent.nodes.category(feet.name) == "water"),
        in_lava = is_liquid_category(feet and feet.name) and
            (miniagi_agent.nodes.category(feet.name) == "lava"),
        dead = (hp or 0) <= 0,
        sleep = sleeping,
        fly = privs.fly == true,
        sneak = controls.sneak == true,
        -- Mineclonia/MTG report sprint through aux1 or a game-specific field.
        sprint = controls.sprint == true or controls.aux1 == true,
    }
end

local function vnorm(v)
    local len = math.sqrt(v.x * v.x + v.y * v.y + v.z * v.z)
    if len < 1e-9 then return { x = 0, y = 0, z = 1 } end
    return { x = v.x / len, y = v.y / len, z = v.z / len }
end

local function vcross(a, b)
    return {
        x = a.y * b.z - a.z * b.y,
        y = a.z * b.x - a.x * b.z,
        z = a.x * b.y - a.y * b.x,
    }
end

local function quantize_distance(distance)
    if not distance then return VIEW_RANGE * 4 end
    local q = math.floor(distance * 4 + 0.5)
    if q < 0 then return 0 end
    if q > VIEW_RANGE * 4 then return VIEW_RANGE * 4 end
    return q
end

local function rle_encode(values, count)
    local out = {}
    local last = values[1]
    local run = 0
    for i = 1, count do
        local value = values[i]
        if value == last then
            run = run + 1
        else
            out[#out + 1] = run
            out[#out + 1] = last
            last = value
            run = 1
        end
    end
    out[#out + 1] = run
    out[#out + 1] = last
    return out
end

-- First hit of one ray.  objects=true and liquids=true, matching the 5.18.1
-- API: core.raycast(pos1, pos2, objects, liquids, pointabilities).
local function cast_view_ray(eye, dir, range)
    local to = {
        x = eye.x + dir.x * range,
        y = eye.y + dir.y * range,
        z = eye.z + dir.z * range,
    }
    local ray = core.raycast(eye, to, true, true)
    if not ray then return { kind = "none", distance = range } end
    while true do
        local point = ray:next()
        if not point then break end
        if point.type == "node" then
            local where = point.under
            local node = where and core.get_node_or_nil(where)
            if node and node.name ~= "ignore" then
                local hit = point.intersection_point or where
                return {
                    kind = "block",
                    name = node.name,
                    pos = { x = where.x, y = where.y, z = where.z },
                    distance = vector.distance(eye, hit),
                    id = miniagi_agent.nodes.category_id(node.name),
                }
            end
        elseif point.type == "object" then
            local obj = point.ref
            if obj then
                local is_self = false
                if obj.is_player then
                    local pok, is_player = pcall(function() return obj:is_player() end)
                    if pok and is_player then
                        local nok, pname = pcall(function() return obj:get_player_name() end)
                        is_self = nok and pname == PLAYER_NAME
                    end
                end
                if not is_self then
                    local le = nil
                    if obj.get_luaentity then
                        local ok, value = pcall(function() return obj:get_luaentity() end)
                        if ok then le = value end
                    end
                    local name
                    if le and le.name then
                        name = le.name
                    elseif obj.is_player and obj:is_player() then
                        name = "player:" .. obj:get_player_name()
                    else
                        name = "object"
                    end
                    local guid = nil
                    if obj.get_guid then
                        local ok, value = pcall(function() return obj:get_guid() end)
                        if ok then guid = value end
                    end
                    local epos = nil
                    local okp, valuep = pcall(function() return obj:get_pos() end)
                    if okp then epos = valuep end
                    local hit = point.intersection_point or epos
                    local distance = hit and vector.distance(eye, hit) or range
                    return {
                        kind = "entity",
                        name = name,
                        guid = guid,
                        itemstring = le and le.itemstring or nil,
                        pos = epos or hit,
                        distance = distance,
                    }
                end
            end
        end
    end
    return { kind = "none", distance = range }
end

local function camera_basis(player, forward)
    local right = vcross(forward, { x = 0, y = 1, z = 0 })
    if right.x * right.x + right.z * right.z < 1e-8 then
        -- Looking straight up/down: keep the horizontal heading from the engine.
        local h = 0
        if player and player.get_look_horizontal then
            local ok, value = pcall(function() return player:get_look_horizontal() end)
            if ok and tonumber(value) then h = tonumber(value) end
        end
        right = { x = -math.cos(h), y = 0, z = math.sin(h) }
    end
    right = vnorm(right)
    return right, vnorm(vcross(right, forward))
end

local function build_view(player, eye, look)
    local t0 = core.get_us_time and core.get_us_time() or 0
    local forward = vnorm(look)
    local right, up = camera_basis(player, forward)
    local ids, dists = {}, {}
    local entities = {}
    local entity_index = {}
    local center_hit = nil
    local n = 0
    for j = 1, VIEW_H do
        local sy = 1 - (j - 1) * 2 / (VIEW_H - 1)
        for i = 1, VIEW_W do
            local dir
            if i == VIEW_CENTER_X and j == VIEW_CENTER_Y then
                dir = forward
            else
                local sx = (i - 1) * 2 / (VIEW_W - 1) - 1
                dir = vnorm({
                    x = forward.x + right.x * sx * VIEW_TAN_X + up.x * sy * VIEW_TAN_Y,
                    y = forward.y + right.y * sx * VIEW_TAN_X + up.y * sy * VIEW_TAN_Y,
                    z = forward.z + right.z * sx * VIEW_TAN_X + up.z * sy * VIEW_TAN_Y,
                })
            end
            local hit = cast_view_ray(eye, dir, VIEW_RANGE)
            local code, distance
            if hit.kind == "block" then
                code = 1 + hit.id
                distance = quantize_distance(hit.distance)
            elseif hit.kind == "entity" then
                local key = hit.guid or hit.name or "entity"
                local idx = entity_index[key]
                -- player.rs rejects a frame with more than 256 entities.  Cap
                -- the table and leave later entity cells as a miss rather than
                -- invalidating an entire take on a crowded frame.
                if not idx and #entities < 256 then
                    idx = #entities + 1
                    entity_index[key] = idx
                    entities[idx] = {
                        name = hit.name,
                        guid = hit.guid or JSON_NULL,
                        itemstring = hit.itemstring or JSON_NULL,
                    }
                end
                if idx then
                    code = 25 + idx
                    distance = quantize_distance(hit.distance)
                else
                    code = 0
                    distance = VIEW_RANGE * 4
                end
            else
                code = 0
                distance = VIEW_RANGE * 4
            end
            n = n + 1
            ids[n] = code
            dists[n] = distance
            if i == VIEW_CENTER_X and j == VIEW_CENTER_Y then
                center_hit = hit
            end
        end
    end
    local view = {
        tick = PLAYER_TICK,
        encoding = "rle2_v1",
        cells = n,
        dim = { VIEW_W, VIEW_H },
        fov = { VIEW_FOV_X, VIEW_FOV_Y },
        range = VIEW_RANGE,
        center = { VIEW_CENTER_X, VIEW_CENTER_Y },
        id_runs = rle_encode(ids, n),
        dist_runs = rle_encode(dists, n),
    }
    if #entities > 0 then view.entities = entities end
    local t1 = core.get_us_time and core.get_us_time() or t0
    view.ms = (t1 - t0) / 1000
    return view, center_hit
end

local function target_from_hit(hit)
    if not hit or hit.kind == "none" or not hit.distance
            or hit.distance > PLAYER_REACH then
        return { hit = false, name = JSON_NULL, pos = JSON_NULL,
                 distance = JSON_NULL, in_reach = false }
    end
    local target = {
        hit = true,
        kind = hit.kind,
        name = hit.name,
        pos = hit.pos,
        distance = hit.distance,
        in_reach = true,
    }
    if hit.guid ~= nil then target.guid = hit.guid end
    if hit.itemstring ~= nil then target.itemstring = hit.itemstring end
    return target
end

local function write_player_state()
    local player = core.get_player_by_name(PLAYER_NAME)
    local connected = player ~= nil
    if PLAYER_LAST_CONNECTED ~= connected then
        core.log("action", MOD .. ": player " .. PLAYER_NAME ..
            (connected and " connected" or " disconnected") ..
            " (player_mode)")
        PLAYER_LAST_CONNECTED = connected
    end
    local now = core.get_gametime and core.get_gametime() or 0
    local t_us = core.get_us_time and core.get_us_time() or 0
    local state = {
        schema = 2,
        obs_version = 2,
        mode = "player",
        player_name = PLAYER_NAME,
        player_connected = connected,
        tick = PLAYER_TICK,
        server_time = now,
        t_us = t_us,
        vox16_tick = VOX16_TICK,
        view_tick = VIEW_TICK,
    }
    local errors = {}
    for i, err in ipairs(PLAYER_ERRORS) do errors[i] = err end
    PLAYER_ERRORS = {}

    if connected then
        local pos = player:get_pos()
        if not pos then
            player_error("no_position")
            state.player_connected = false
            state.errors = errors
        else
            PLAYER_META_OK = false
            PLAYER_META = nil
            local props = player:get_properties() or {}
            local vel = player:get_velocity() or { x = 0, y = 0, z = 0 }
            local look = vnorm(player:get_look_dir() or { x = 0, y = 0, z = 1 })
            local eye_height = tonumber(props.eye_height) or 1.625
            local eye = { x = pos.x, y = pos.y + eye_height, z = pos.z }
            local hp = player:get_hp() or 0
            local controls = player:get_player_control() or {}
            local meta = player_meta(player)
            local hunger = read_hunger(player, meta)
            local inv = nil
            local iok, value = pcall(function() return player:get_inventory() end)
            if iok then inv = value end
            local main = inv_list_json(inv, "main", 36, 9)
            local craft = inv_list_json(inv, "craft", 9, 3)
            local armor = inv_list_json(inv, "armor", 5, 1)
            local offhand = inv_list_json(inv, "offhand", 1, 1)
            local hand = inv_list_json(inv, "hand", 1, 1)
            local hotbar9 = {}
            for i = 1, 9 do hotbar9[i] = main.items[i] or JSON_NULL end
            local wielded = JSON_NULL
            local wield_ok, stack = pcall(function()
                return player:get_wielded_item()
            end)
            if wield_ok then wielded = stack_table(stack) end
            local wield_index = 0
            if player.get_wield_index then
                local wok, index = pcall(function()
                    return player:get_wield_index()
                end)
                if wok and tonumber(index) then wield_index = tonumber(index) end
            end
            local yaw = atan2(look.x, look.z)
            local pitch = math.asin(math.max(-1, math.min(1, look.y)))
            local flags = player_flags(player, pos, vel, controls, hp,
                PLAYER_NAME)
            state.pos = { x = pos.x, y = pos.y, z = pos.z }
            state.vel = { x = vel.x or 0, y = vel.y or 0, z = vel.z or 0 }
            state.look = { x = look.x, y = look.y, z = look.z }
            state.yaw = yaw
            state.pitch = pitch
            state.eye = { x = 0, y = eye_height, z = 0 }
            state.hp = hp
            state.hp_max = tonumber(props.hp_max) or 20
            if player.get_breath then
                local bok, breath = pcall(function() return player:get_breath() end)
                state.breath = bok and tonumber(breath) or JSON_NULL
            else
                state.breath = JSON_NULL
            end
            state.breath_max = tonumber(props.breath_max) or 0
            state.hunger = hunger.hunger
            state.food = hunger.food
            state.saturation = hunger.saturation
            state.exhaustion = hunger.exhaustion
            state.hunger_model = hunger.hunger_model
            state.xp = read_xp(player)
            state.gamemode = read_gamemode(player)
            state.dimension = read_dimension(pos)
            -- `server_time` is seconds since world creation, not a phase.
            -- Record the exact phase and day count too; the tokenizer uses
            -- `tod` so day length and time skips cannot distort it.
            if core.get_timeofday then state.tod = core.get_timeofday() end
            if core.get_day_count then state.day_count = core.get_day_count() end
            state.controls = controls
            state.inventory_v2 = {
                main = main, craft = craft, armor = armor,
                offhand = offhand, hand = hand,
            }
            state.hotbar9 = hotbar9
            state.wielded = wielded
            state.wield_index = wield_index
            local center_hit = nil
            if PLAYER_TICK % 4 == 0 then
                local vok, view, ch = pcall(build_view, player, eye, look)
                if vok and view then
                    center_hit = ch
                    VIEW_TICK = PLAYER_TICK
                    VIEW_FRAMES = VIEW_FRAMES + 1
                    local ms = view.ms or 0
                    VIEW_MS_TOTAL = VIEW_MS_TOTAL + ms
                    if ms > VIEW_MS_MAX then VIEW_MS_MAX = ms end
                    VIEW_LAST_MS = ms
                    if VIEW_FRAMES % 20 == 1 then
                        local eok, text = pcall(encode, view)
                        if eok then VIEW_LAST_BYTES = #text end
                    end
                    state.view_tick = VIEW_TICK
                    state.view_dim = { VIEW_W, VIEW_H }
                    state.view_fov = { VIEW_FOV_X, VIEW_FOV_Y }
                    state.view_range = VIEW_RANGE
                    state.view_encoding = "rle2_v1"
                    state.view = view
                else
                    player_error("view:" .. tostring(view or ch))
                end
            end
            state.view_tick = VIEW_TICK
            if not center_hit then
                local tok, hit = pcall(cast_view_ray, eye, look, VIEW_RANGE)
                if tok then center_hit = hit
                else player_error("center:" .. tostring(hit)) end
            end
            state.target = target_from_hit(center_hit)
            state.flags = flags
            if PLAYER_TICK % 4 == 0 and miniagi_agent
                    and miniagi_agent.voxels then
                local v16 = miniagi_agent.voxels.capture(pos, 8)
                if v16 and v16.ok then
                    v16.tick = PLAYER_TICK
                    VOX16_TICK = PLAYER_TICK
                    state.vox16_tick = VOX16_TICK
                    state.vox16 = v16
                else
                    -- A failed capture has empty runs and would fail the
                    -- dataset check for the whole take.  Omit the frame and
                    -- count the error instead; the next capture can recover.
                    player_error("vox16:" .. tostring(v16 and v16.reason or "nil"))
                end
            end
        end
    end
    state.errors = errors

    local ok, text = pcall(encode, state)
    if not ok then
        player_error("state_encode")
        core.log("error", MOD .. ": player state encode failed: " .. tostring(text))
    else
        local wok, werr = write_atomic(state_path, text)
        if not wok then
            player_error("state_write")
            core.log("error", MOD .. ": player state write failed: " .. tostring(werr))
        end
    end

    local status = {
        mode = "player",
        player = PLAYER_NAME,
        connected = connected,
        tick = PLAYER_TICK,
        vox16_tick = VOX16_TICK,
        view_tick = VIEW_TICK,
        view_frames = VIEW_FRAMES,
        view_ms_avg = VIEW_FRAMES > 0 and (VIEW_MS_TOTAL / VIEW_FRAMES) or 0,
        view_ms_max = VIEW_MS_MAX,
        view_last_ms = VIEW_LAST_MS,
        view_bytes = VIEW_LAST_BYTES,
        view_dim = { VIEW_W, VIEW_H },
        errors = errors,
        updated = os.time(),
        state_path = state_path,
    }
    local sok, stext = pcall(encode, status)
    if sok then
        local wok, werr = write_atomic(player_status_path, stext)
        if not wok then core.log("error", MOD .. ": bridge.json failed: " .. tostring(werr)) end
    end
end

if PLAYER_MODE then
    core.log("action", MOD .. ": player observation mode player=" .. PLAYER_NAME ..
        " state=" .. state_path)
    core.register_globalstep(function(dtime)
        PLAYER_ACC = PLAYER_ACC + dtime
        local budget = 2
        while PLAYER_ACC >= TICK and budget > 0 do
            PLAYER_ACC = PLAYER_ACC - TICK
            PLAYER_TICK = PLAYER_TICK + 1
            write_player_state()
            budget = budget - 1
        end
        if PLAYER_ACC >= TICK then PLAYER_ACC = 0 end
    end)
end

-- ---------------------------------------------------------------------------
-- Autospawn (headless autotest and normal play)
-- ---------------------------------------------------------------------------
local function try_autospawn()
    if PLAYER_MODE then return true end
    if not setting_bool("miniagi.autospawn", true) then
        return true
    end
    if not spawn then return false end
    local existing = nearest_npc(spawn, 8)
    if existing then
        existing.spawn_pos = spawn
        existing.spawn_yaw = spawn_yaw
        existing.spawn_tree = spawn_tree
        return true
    end
    local obj = core.add_entity(spawn, MOD .. ":npc")
    if obj then
        local ent = obj:get_luaentity()
        if ent then
            ent.spawn_pos = spawn
            ent.spawn_yaw = spawn_yaw
            ent.spawn_tree = spawn_tree
            ent.object:set_yaw(-(spawn_yaw or 0))
            ent.pitch = 0
            ent.npc_name = "npc"
            reset_episode(ent, 1)
        end
        core.log("action", MOD .. ": autospawned npc at " .. core.pos_to_string(spawn))
        return true
    end
    return false
end

if not PLAYER_MODE then
    core.after(2.0, function()
        begin_spawn_search(function(pos, yaw)
            local tries = 0
            local function attempt()
                tries = tries + 1
                if try_autospawn() or tries > 30 then return end
                core.after(1.0, attempt)
            end
            attempt()
        end)
    end)
end

core.log("action", MOD .. ": bridge dir " .. dir)
