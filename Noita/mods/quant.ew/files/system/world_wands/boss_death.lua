-- Appended only to a dedicated vanilla boss death callback.
if type(death)=="function" then
    local original=death
    local rewards=dofile_once("mods/quant.ew/files/system/world_wands/boss_rewards.lua")
    function death(...) return rewards.run(original,...) end
end
