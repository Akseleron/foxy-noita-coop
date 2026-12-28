-- Never attach the physics/pickup asset itself as a generic source file.
-- Noita can reuse that script's callback environment after a real pickup,
-- then the append sees the previous network wrapper instead of vanilla.
local entity = GetUpdatedEntityID()
local component = GetUpdatedComponentID()
if not entity or entity == 0 or not EntityGetIsAlive(entity)
    or not component or component == 0 or not ComponentHasTag(component, "ew_foxy_chest_replay")
    or not EntityHasTag(entity, "ew_no_enemy_sync") then return end

local scripts = dofile_once("mods/quant.ew/files/system/world_wands/chest_scripts.lua")
local chest = dofile_once("mods/quant.ew/files/system/world_wands/chest.lua")
local function run()
    for _,c in ipairs(EntityGetComponentIncludingDisabled(entity, "LuaComponent") or {}) do
        local file = ComponentGetValue2(c, "script_physics_body_modified")
        if scripts[file] then
            -- Load a fresh callback per roll. The chest's own append leaves
            -- on_open intact only for this marked replay component.
            on_open = nil
            dofile(file)
            if type(on_open) ~= "function" then error("Missing reward callback for "..file) end
            return chest.open(on_open, entity, true)
        end
    end
    error("Missing vanilla reward script on replay chest")
end
local ok,why = pcall(run)
if EntityGetIsAlive(entity) then EntityKill(entity) end
if not ok then error(why,0) end
