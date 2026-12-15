-- miniagi_agent: reusable observation primitives for the v2 agent.
--
-- The deployed agent is a real player driven by a bot client.  This mod only
-- provides the semantic node palette and the source-agnostic 16^3 voxel
-- capture; it deliberately has no NPC inventory, crafting, task or policy code.
-- The v1 miniagi_bridge NPC remains as a regression baseline and loads this
-- module for node classification.

local MOD = "miniagi_agent"

dofile(core.get_modpath(MOD) .. "/nodes.lua")
dofile(core.get_modpath(MOD) .. "/voxels.lua")

core.log("action", MOD .. ": semantic palette (" ..
    #miniagi_agent.nodes.palette() .. " categories) and voxel capture loaded")
