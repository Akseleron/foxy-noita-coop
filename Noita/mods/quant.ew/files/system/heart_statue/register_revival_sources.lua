-- Register before world/chunk creation, including callbacks already read by the engine.
local root = "mods/quant.ew/files/system/heart_statue/"
for _, file in ipairs({"heart","heart_better","heart_evil","heart_fullhp","heart_fullhp_temple","orb_pickup"}) do
    ModLuaFileAppend("data/scripts/items/"..file..".lua", root.."pickup_"..file..".lua")
end
-- The last Holy Mountain uses the boss arena biome's own spawn_hp.
for _, file in ipairs({"temple_altar","temple_altar_left","temple_altar_right","boss_arena"}) do
    ModLuaFileAppend("data/scripts/biomes/"..file..".lua", root.."altar_minus16.lua")
end
for _, file in ipairs({"temple_altar_right_snowcastle","temple_altar_right_snowcave"}) do
    ModLuaFileAppend("data/scripts/biomes/"..file..".lua", root.."altar_zero.lua")
end
