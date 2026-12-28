-- A marked replay uses a separate script context. Leave its fresh vanilla
-- function in place. Normal biome includes have no updated component.
local replay = GetUpdatedComponentID()
if replay and replay ~= 0 and ComponentHasTag(replay, "ew_foxy_chest_replay") then return end

local old = on_open
local personal_chest = dofile_once("mods/quant.ew/files/system/world_wands/chest.lua")
function on_open(entity_item)
    if type(old) ~= "function" then return end
    local gid
    for _, v in ipairs(EntityGetComponent(entity_item, "VariableStorageComponent") or {}) do
        if ComponentGetValue2(v, "name") == "ew_gid_lid" then
            gid = v
            break
        end
    end
    if gid ~= nil then
        local rand_x, rand_y = -1, -1
        local x, y = EntityGetTransform(entity_item)
        local position_comp = EntityGetFirstComponent(entity_item, "PositionSeedComponent")
        if position_comp ~= nil then
            rand_x = tonumber(ComponentGetValue(position_comp, "pos_x"))
            rand_y = tonumber(ComponentGetValue(position_comp, "pos_y"))
        end
        local is_mine = false
        if ComponentGetValue2(gid, "value_bool") then
            is_mine = true
        end
        gid = ComponentGetValue2(gid, "value_string")
        CrossCall("ew_chest_opened", x, y, rand_x, rand_y, EntityGetFilename(entity_item), gid, is_mine)
    else
        personal_chest.open(old, entity_item)
        if EntityGetIsAlive(entity_item) then EntityKill(entity_item) end
    end
end
