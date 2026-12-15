-- Pure-Lua voxel capture test with a stubbed VoxelManip.  Run from
-- ferncove/apps/trainer with a Lua 5.1 interpreter:
--   lua mods/miniagi_agent/tests/voxels_test.lua

_G.core = {
    registered_nodes = {},
    get_item_group = function() return 0 end,
    get_name_from_content_id = function(cid)
        return ({ [0] = "air", [1] = "mcl_core:stone",
                  [2] = "mcl_core:dirt_with_grass", [3] = "unknown" })[cid]
    end,
}
_G.miniagi_agent = {}

dofile("mods/miniagi_agent/nodes.lua")

local data = {}
for i = 1, 4096 do data[i] = 0 end
local vm = {
    read_from_map = function(self, minp, maxp) return minp, maxp end,
    get_data = function(self) return data end,
    get_param2_data = function(self) return {} end,
    get_light_data = function(self) return {} end,
}
_G.core.get_voxel_manip = function() return vm end

dofile("mods/miniagi_agent/voxels.lua")
local vox = miniagi_agent.voxels

local function eq(actual, expected, label)
    if actual ~= expected then
        error(string.format("%s: expected %s, got %s",
            label, tostring(expected), tostring(actual)))
    end
end

local out = vox.capture({ x = 3.7, y = 10.2, z = -4.1 }, 8)
eq(out.ok, true, "capture ok")
eq(out.dim, 16, "dim")
eq(out.min[1], -5, "min x")
eq(out.min[2], 2, "min y")
eq(out.min[3], -13, "min z")
eq(out.missing, 0, "missing")
local total = 0
for i = 1, #out.runs, 2 do total = total + out.runs[i] end
eq(total, 4096, "rle total")
eq(#out.runs, 2, "uniform run pairs")
eq(out.runs[1], 4096, "uniform count")
eq(out.runs[2], 0, "air category id")

data[1] = 3
vox.invalidate()
data[1] = 3
local unknown = vox.capture({ x = 3.7, y = 10.2, z = -4.1 }, 8)
eq(unknown.missing, 1, "unknown counts missing")
eq(unknown.content_map_ver, 2, "cache generation bumped")

print("voxels_test: ok (16^3 RLE, missing=1, source position)")
