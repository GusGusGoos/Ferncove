-- Semantic node palette for the v2 Mineclonia agent.
--
-- This file deliberately has no game-specific hard dependency.  It reads
-- groups through core.get_item_group when that function exists and falls back
-- to registered node/item definitions.  It can be loaded in a plain Lua
-- interpreter with a stubbed core table (see tests/nodes_test.lua).
--
-- Category ids are 0-based indices into PALETTE.  The order is part of the v2
-- observation schema: never reorder or insert without bumping SCHEMA_VERSION.

local A = rawget(_G, "miniagi_agent") or {}
_G.miniagi_agent = A

local PALETTE = {
    "air", "grass", "dirt", "stone", "cobble", "log", "planks", "leaves",
    "sand", "gravel", "water", "lava", "coal_ore", "iron_ore", "copper_ore",
    "gold_ore", "diamond_ore", "crafting_table", "furnace", "chest", "torch",
    "food", "plant", "bedrock", "other",
}

local ID = {}
for i, name in ipairs(PALETTE) do ID[name] = i - 1 end

local EXACT = {}
local function exact(category, names)
    for _, name in ipairs(names) do EXACT[name] = category end
end

exact("air", { "air" })
exact("grass", {
    "default:dirt_with_grass", "default:dirt_with_grass_footsteps",
    "default:dirt_with_dry_grass", "default:dirt_with_snow",
    "default:dirt_with_rainforest_litter",
    "default:dirt_with_coniferous_litter",
    "default:dry_dirt_with_dry_grass",
    "mcl_core:dirt_with_grass", "mcl_core:grass_path",
    "mcl_core:grass_block",
})
exact("dirt", {
    "default:dirt", "default:dry_dirt", "default:permafrost",
    "default:permafrost_with_stones", "default:permafrost_with_moss",
    "mcl_core:dirt", "mcl_core:coarse_dirt", "mcl_core:podzol",
    "mcl_core:mycelium", "mcl_core:clay", "mcl_core:mud",
})
exact("stone", {
    "default:stone", "default:desert_stone", "default:stonebrick",
    "default:stone_block", "default:desert_stone_block",
    "default:sandstone", "default:desert_sandstone",
    "default:silver_sandstone", "default:sandstone_block", "default:obsidian",
    "mcl_core:stone", "mcl_core:stonebrick", "mcl_core:stonebrickcarved",
    "mcl_core:stonebrickcracked", "mcl_core:stonebrickmossy",
    "mcl_core:stone_smooth", "mcl_core:granite", "mcl_core:granite_smooth",
    "mcl_core:andesite", "mcl_core:andesite_smooth", "mcl_core:diorite",
    "mcl_core:diorite_smooth", "mcl_core:sandstone", "mcl_core:redsandstone",
    "mcl_core:sandstonesmooth", "mcl_core:sandstonesmooth2",
    "mcl_core:sandstonecarved", "mcl_core:redsandstonesmooth",
    "mcl_core:redsandstonesmooth2", "mcl_core:redsandstonecarved",
    "mcl_core:obsidian", "mcl_deepslate:deepslate",
})
exact("cobble", {
    "default:cobble", "default:mossycobble", "default:desert_cobble",
    "mcl_core:cobble", "mcl_core:mossycobble",
})
exact("log", {
    "default:tree", "default:jungletree", "default:acacia_tree",
    "default:aspen_tree", "default:pine_tree", "default:bush_stem",
})
exact("planks", {
    "default:wood", "default:junglewood", "default:acacia_wood",
    "default:aspen_wood", "default:pine_wood",
})
exact("leaves", {
    "default:leaves", "default:jungleleaves", "default:acacia_leaves",
    "default:aspen_leaves", "default:pine_needles", "default:bush_leaves",
    "default:acacia_bush_leaves", "default:pine_bush_needles",
    "default:blueberry_bush_leaves",
    "default:blueberry_bush_leaves_with_berries",
})
exact("sand", {
    "default:sand", "default:desert_sand", "default:silver_sand",
    "default:sand_with_kelp", "mcl_core:sand", "mcl_core:redsand",
})
exact("gravel", { "default:gravel", "mcl_core:gravel" })
exact("water", {
    "default:water_source", "default:water_flowing",
    "default:river_water_source", "default:river_water_flowing",
    "mcl_core:water_source", "mcl_core:water_flowing",
})
exact("lava", {
    "default:lava_source", "default:lava_flowing",
    "mcl_core:lava_source", "mcl_core:lava_flowing",
    "mcl_nether:nether_lava_source", "mcl_nether:nether_lava_flowing",
})
exact("coal_ore", {
    "default:coal_ore", "default:stone_with_coal",
    "mcl_core:stone_with_coal", "mcl_deepslate:deepslate_with_coal",
})
exact("iron_ore", {
    "default:iron_ore", "default:stone_with_iron",
    "mcl_core:stone_with_iron", "mcl_deepslate:deepslate_with_iron",
})
exact("copper_ore", {
    "default:copper_ore", "default:stone_with_copper",
    "mcl_copper:stone_with_copper", "mcl_deepslate:deepslate_with_copper",
})
exact("gold_ore", {
    "default:gold_ore", "default:stone_with_gold",
    "mcl_core:stone_with_gold", "mcl_deepslate:deepslate_with_gold",
})
exact("diamond_ore", {
    "default:diamond_ore", "default:stone_with_diamond",
    "mcl_core:stone_with_diamond", "mcl_deepslate:deepslate_with_diamond",
})
exact("crafting_table", {
    "default:crafting_table", "mcl_crafting_table:crafting_table",
    "miniagi_arena:table",
})
exact("furnace", {
    "default:furnace", "default:furnace_active",
    "mcl_furnaces:furnace", "mcl_furnaces:furnace_active",
})
exact("chest", {
    "default:chest", "default:chest_locked",
    "mcl_chests:chest", "mcl_chests:chest_small",
    "mcl_chests:trapped_chest", "mcl_chests:trapped_chest_small",
    "mcl_chests:ender_chest", "mcl_chests:ender_chest_small",
})
exact("torch", {
    "default:torch", "mcl_torches:torch", "mcl_torches:torch_wall",
    "mcl_redstone_torch:redstoneblock",
})
-- Food nodes.  Mineclonia's berry bushes and mushrooms deliberately have no
-- food/eatable group, so exact names are required (live test REPORT.md 211-212).
exact("food", {
    "default:apple", "default:blueberry_bush_leaves_with_berries",
    "flowers:mushroom_brown", "flowers:mushroom_red",
    "mcl_core:apple", "mcl_core:apple_gold",
    "mcl_farming:sweet_berry", "mcl_farming:sweet_berry_bush_2",
    "mcl_farming:sweet_berry_bush_3",
    "mcl_mushrooms:mushroom_brown", "mcl_mushrooms:mushroom_red",
})
exact("plant", {
    "default:sapling", "default:grass_1", "default:grass_2",
    "default:grass_3", "default:grass_4", "default:grass_5",
    "default:dry_grass_1", "default:dry_grass_2", "default:dry_grass_3",
    "default:dry_grass_4", "default:dry_grass_5",
    "default:marram_grass_1", "default:marram_grass_2",
    "default:marram_grass_3", "mcl_trees:sapling_oak",
})
exact("bedrock", { "default:bedrock", "mcl_core:bedrock" })

local function group_value(name, group)
    local core = rawget(_G, "core")
    if type(core) == "table" and type(core.get_item_group) == "function" then
        local ok, value = pcall(core.get_item_group, name, group)
        if ok and tonumber(value) then return tonumber(value) end
    end
    if type(core) ~= "table" then return 0 end
    local def
    if core.registered_nodes then def = core.registered_nodes[name] end
    if not def and core.registered_items then def = core.registered_items[name] end
    local groups = def and def.groups or {}
    return tonumber(groups[group]) or 0
end

local function ore_from_name(name)
    local metal = name:match("_with_(coal|iron|copper|gold|diamond)$")
        or name:match("_(coal|iron|copper|gold|diamond)_ore$")
        or name:match("^[^:]+:(coal|iron|copper|gold|diamond)_ore$")
    if metal then return metal .. "_ore" end
    return nil
end

-- Group order is the documented priority.  tree/wood/leaves are separate
-- because Mineclonia uses them for logs/planks/leaves.  `ore` has no metal in
-- the group itself, so the name suffix supplies the palette category.
local GROUPS = {
    { "tree", "log" },
    { "wood", "planks" },
    { "leaves", "leaves" },
    { "stone", "stone" },
    { "cobble", "cobble" },
    { "sand", "sand" },
    { "soil", "dirt" },
    { "water", "water" },
    { "lava", "lava" },
    { "ore", "ore" },
    { "crafting_table", "crafting_table" },
    { "furnace", "furnace" },
    { "container", "chest" },
    { "torch", "torch" },
    { "food", "food" },
    { "plant", "plant" },
    { "sapling", "plant" },
    { "flower", "plant" },
    { "flora", "plant" },
    { "bedrock", "bedrock" },
}

local SUFFIX = {
    { "_with_coal$", "coal_ore" }, { "_with_iron$", "iron_ore" },
    { "_with_copper$", "copper_ore" }, { "_with_gold$", "gold_ore" },
    { "_with_diamond$", "diamond_ore" },
    { "_coal_ore$", "coal_ore" }, { "_iron_ore$", "iron_ore" },
    { "_copper_ore$", "copper_ore" }, { "_gold_ore$", "gold_ore" },
    { "_diamond_ore$", "diamond_ore" },
    { "_log$", "log" }, { "_wood$", "planks" }, { "_planks$", "planks" },
    { "_leaves$", "leaves" }, { "_stone$", "stone" },
    { "_cobble$", "cobble" }, { "_ore$", "ore" }, { "_sand$", "sand" },
    { "_dirt$", "dirt" }, { "_gravel$", "gravel" }, { "_water$", "water" },
    { "_lava$", "lava" }, { "_table$", "crafting_table" },
    { "_furnace$", "furnace" }, { "_chest$", "chest" },
    { "_torch$", "torch" }, { "_apple$", "food" }, { "_berry$", "food" },
    { "_mushroom$", "food" },
}

local function category(name)
    if type(name) ~= "string" or name == "" then return "other" end
    local found = EXACT[name]
    if found then return found end
    for _, spec in ipairs(GROUPS) do
        if group_value(name, spec[1]) > 0 then
            if spec[2] == "ore" then return ore_from_name(name) or "stone" end
            return spec[2]
        end
    end
    for _, spec in ipairs(SUFFIX) do
        if name:match(spec[1]) then
            if spec[2] == "ore" then return ore_from_name(name) or "stone" end
            return spec[2]
        end
    end
    -- Mineclonia leaves are `mcl_trees:leaves_<species>`: the group is the
    -- reliable test, but this prefix also covers a missing/stubbed group.
    if name:match(":leaves_") then return "leaves" end
    if name:match(":tree_") then return "log" end
    if name:match(":wood_") then return "planks" end
    return "other"
end

local function category_id(name)
    return ID[category(name)] or ID.other
end

local function palette()
    local out = {}
    for i, name in ipairs(PALETTE) do out[i] = name end
    return out
end

A.nodes = {
    category = category,
    category_id = category_id,
    palette = palette,
    PALETTE = PALETTE,
    ID = ID,
}
