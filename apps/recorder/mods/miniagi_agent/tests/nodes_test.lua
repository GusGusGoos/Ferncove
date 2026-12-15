-- Pure-Lua palette test.  Run from ferncove/apps/trainer:
--   lua mods/miniagi_agent/tests/nodes_test.lua
-- or with any Lua 5.1 interpreter.  No Luanti engine is required.

local GROUPS = {
    ["mcl_core:stone"] = { stone = 1 },
    ["mcl_core:cobble"] = { cobble = 1 },
    ["mcl_core:mossycobble"] = {},
    ["mcl_trees:tree_oak"] = { tree = 1 },
    ["mcl_trees:wood_oak"] = { wood = 1 },
    ["mcl_trees:leaves_oak"] = { leaves = 1 },
    ["mcl_farming:sweet_berry_bush_0"] = { plant = 1, sweet_berry = 1 },
    ["mcl_core:water_source"] = { water = 3, liquid = 3 },
    ["mcl_core:lava_source"] = { lava = 3, liquid = 2 },
    ["mcl_crafting_table:crafting_table"] = { crafting_table = 9 },
    ["mcl_furnaces:furnace"] = { furnace = 1, container = 4 },
    ["mcl_chests:chest_small"] = { container = 2 },
    ["mcl_torches:torch"] = { torch = 1 },
    ["mcl_mushrooms:mushroom_brown"] = { mushroom = 1 },
    ["mcl_core:bedrock"] = { bedrock = 1 },
}

_G.core = {
    registered_nodes = {},
    get_item_group = function(name, group)
        local groups = GROUPS[name]
        return groups and groups[group] or 0
    end,
}
_G.miniagi_agent = {}

dofile("mods/miniagi_agent/nodes.lua")
local nodes = miniagi_agent.nodes

local function eq(actual, expected, label)
    if actual ~= expected then
        error(string.format("%s: expected %s, got %s",
            label, tostring(expected), tostring(actual)))
    end
end

eq(#nodes.palette(), 25, "palette size")
eq(nodes.palette()[1], "air", "palette first")
eq(nodes.palette()[25], "other", "palette last")
eq(nodes.category("air"), "air", "air")
eq(nodes.category("mcl_core:dirt_with_grass"), "grass", "grass exact")
eq(nodes.category("mcl_core:dirt"), "dirt", "dirt exact")
eq(nodes.category("mcl_core:stone"), "stone", "stone group")
eq(nodes.category("mcl_core:cobble"), "cobble", "cobble group")
eq(nodes.category("mcl_core:mossycobble"), "cobble", "cobble exact")
eq(nodes.category("mcl_trees:tree_oak"), "log", "log group")
eq(nodes.category("mcl_trees:wood_oak"), "planks", "planks group")
eq(nodes.category("mcl_trees:leaves_oak"), "leaves", "leaves group")
eq(nodes.category("mcl_core:sand"), "sand", "sand exact")
eq(nodes.category("mcl_core:gravel"), "gravel", "gravel exact")
eq(nodes.category("mcl_core:water_source"), "water", "water group")
eq(nodes.category("mcl_core:lava_source"), "lava", "lava group")
eq(nodes.category("mcl_core:stone_with_coal"), "coal_ore", "coal exact")
eq(nodes.category("mcl_deepslate:deepslate_with_iron"), "iron_ore", "iron suffix")
eq(nodes.category("mcl_copper:stone_with_copper"), "copper_ore", "copper exact")
eq(nodes.category("mcl_core:stone_with_gold"), "gold_ore", "gold exact")
eq(nodes.category("mcl_core:stone_with_diamond"), "diamond_ore", "diamond exact")
eq(nodes.category("mcl_crafting_table:crafting_table"), "crafting_table", "table")
eq(nodes.category("mcl_furnaces:furnace"), "furnace", "furnace")
eq(nodes.category("mcl_chests:chest_small"), "chest", "chest")
eq(nodes.category("mcl_torches:torch"), "torch", "torch")
eq(nodes.category("mcl_farming:sweet_berry_bush_0"), "plant", "berry bush plant")
eq(nodes.category("mcl_farming:sweet_berry_bush_2"), "food", "berry exact")
eq(nodes.category("mcl_mushrooms:mushroom_brown"), "food", "mushroom exact")
eq(nodes.category("mcl_core:bedrock"), "bedrock", "bedrock")
eq(nodes.category("mcl_core:unknown_walkable"), "other", "unknown")
eq(nodes.category_id("air"), 0, "air id")
eq(nodes.category_id("other"), 24, "other id")

print("nodes_test: ok (25 categories)")
