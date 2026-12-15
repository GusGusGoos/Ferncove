-- 16^3 semantic voxel observation for the v2 agent.
--
-- capture(source, half) accepts either a position table {x=,y=,z=} or any
-- object with get_pos() (a real player ObjectRef, or a legacy NPC).  This is
-- deliberately source-agnostic so the real-player bot bridge can reuse it.
-- The result is RLE-only: no 4096-element JSON array is written.

local A = rawget(_G, "miniagi_agent") or {}
_G.miniagi_agent = A
local nodes = A.nodes
if not nodes then
    error("miniagi_agent.voxels requires nodes.lua to load first")
end

local OTHER = nodes.category_id("other")
local content_cache = {}
local map_generation = 1

local function content_category(cid)
    local hit = content_cache[cid]
    if hit then return hit.id, hit.missing end
    local core = rawget(_G, "core")
    local name
    if type(core) == "table" and type(core.get_name_from_content_id) == "function" then
        local ok, value = pcall(core.get_name_from_content_id, cid)
        if ok then name = value end
    end
    local missing = false
    if type(name) ~= "string" or name == "" or name == "unknown"
            or name == "ignore" then
        name = "other"
        missing = true
    end
    local id = nodes.category_id(name)
    if id == OTHER and name ~= "other" then missing = true end
    hit = { id = id, missing = missing }
    content_cache[cid] = hit
    return id, missing
end

local function invalidate()
    content_cache = {}
    map_generation = map_generation + 1
    return map_generation
end

local function source_position(source)
    if type(source) == "table" and tonumber(source.x) and tonumber(source.y)
            and tonumber(source.z) then
        return source
    end
    if source ~= nil and type(source.get_pos) == "function" then
        local ok, pos = pcall(source.get_pos, source)
        if ok then return pos end
    end
    return nil
end

local function capture(source, half)
    half = tonumber(half) or 8
    half = math.max(1, math.min(32, math.floor(half)))
    local dim = half * 2
    local out = {
        tick = 0,
        min = { 0, 0, 0 },
        dim = dim,
        runs = {},
        content_map_ver = map_generation,
        missing = dim * dim * dim,
        ok = false,
        reason = "unavailable",
        light_available = false,
    }
    local pos = source_position(source)
    if not pos then
        out.reason = "no_position"
        return out
    end
    local ok
    local center = {
        x = math.floor(pos.x), y = math.floor(pos.y), z = math.floor(pos.z),
    }
    local minp = {
        x = center.x - half, y = center.y - half, z = center.z - half,
    }
    local maxp = {
        x = minp.x + dim - 1, y = minp.y + dim - 1, z = minp.z + dim - 1,
    }
    out.min = { minp.x, minp.y, minp.z }
    if type(core) ~= "table" or type(core.get_voxel_manip) ~= "function" then
        out.reason = "no_voxel_manip"
        return out
    end

    local vm, emin, emax
    ok, vm, emin, emax = pcall(function()
        local v = core.get_voxel_manip()
        local lo, hi = v:read_from_map(minp, maxp)
        return v, lo, hi
    end)
    if not ok or not vm or not emin or not emax then
        out.reason = "read_failed"
        return out
    end
    local data
    ok, data = pcall(function() return vm:get_data() end)
    if not ok or type(data) ~= "table" then
        out.reason = "no_data"
        return out
    end
    -- Read the auxiliary maps when present; schema v2 does not serialise them
    -- yet, but probing them here keeps the capability visible.
    if type(vm.get_param2_data) == "function" then
        pcall(function() return vm:get_param2_data() end)
    end
    if type(vm.get_light_data) == "function" then
        local lok = pcall(function() return vm:get_light_data() end)
        out.light_available = lok
    end

    local ex = emax.x - emin.x + 1
    local ey = emax.y - emin.y + 1
    local area = ex * ey
    local runs, count, previous, missing = {}, 0, nil, 0
    for z = minp.z, maxp.z do
        local dz = z - emin.z
        for y = minp.y, maxp.y do
            local dy = y - emin.y
            for x = minp.x, maxp.x do
                local dx = x - emin.x
                local cat
                if dx < 0 or dy < 0 or dz < 0 or dx >= ex or dy >= ey
                        or z - emin.z >= (emax.z - emin.z + 1) then
                    cat = OTHER
                    missing = missing + 1
                else
                    local index = (z - emin.z) * area
                        + (y - emin.y) * ex + (x - emin.x) + 1
                    local cid = data[index]
                    if cid == nil then
                        cat = OTHER
                        missing = missing + 1
                    else
                        local miss
                        cat, miss = content_category(cid)
                        if miss then missing = missing + 1 end
                    end
                end
                if count > 0 and previous == cat then
                    count = count + 1
                else
                    if count > 0 then
                        runs[#runs + 1] = count
                        runs[#runs + 1] = previous
                    end
                    count, previous = 1, cat
                end
            end
        end
    end
    if count > 0 then
        runs[#runs + 1] = count
        runs[#runs + 1] = previous
    end

    out.runs = runs
    out.missing = missing
    out.content_map_ver = map_generation
    out.ok = true
    out.reason = "ok"
    return out
end

A.voxels = {
    capture = capture,
    invalidate = invalidate,
    content_map_version = function() return map_generation end,
}
