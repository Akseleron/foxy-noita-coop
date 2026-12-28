-- Called only during a vanilla biome's `spawn_wands` callback. Never scan the
-- game world for arbitrary wands, since a player may drop theirs at any time.
local M = {}
local stock = dofile_once("mods/quant.ew/files/system/shop_slots/stock.lua")
local is_world_wand = dofile_once("mods/quant.ew/files/system/world_wands/assets.lua")
local pickup_script = "mods/quant.ew/files/system/world_wands/pickup.lua"

function M.mark(entity,key)
    if not stock.mark(entity,key) then return false end
    local c=EntityGetFirstComponentIncludingDisabled(entity,"LuaComponent","ew_foxy_world_wand")
    if not c or c==0 then
        EntityAddComponent2(entity, "LuaComponent", {
            _tags = "ew_foxy_world_wand,ew_remove_on_send",
            script_item_picked_up = pickup_script,
            execute_every_n_frame = -1,
            remove_after_executed = false,
        })
    end
    return true
end

-- CreateItemActionEntity bypasses EntityLoad. Only adopt unattached cards
-- created synchronously inside a real loot callback. Never tag a wand's
-- child spells or any prior drops in the area.
function M.mark_cards(first,last,source)
    local ordinal=0
    for id=first,last do
        if EntityGetIsAlive(id) and EntityGetRootEntity(id)==id then
            local action=EntityGetFirstComponentIncludingDisabled(id,"ItemActionComponent")
            if action and action~=0 then
                ordinal=ordinal+1
                M.mark(id,source..":card:"..ordinal)
            end
        end
    end
end

function M.run(fn, allow_shared, key, ...)
    local load, camera_load = EntityLoad, EntityLoadCameraBound
    local slot = 0
    local function wrap(original)
        return function(path, x, y, ...)
            if not is_world_wand(path) then
                if allow_shared then
                    return original(path, x, y, ...)
                end
                return 0
            end
            slot = slot + 1
            local flag = key .. "_" .. slot
            if GameHasFlagRun(flag) or stock.was_claimed("wand:"..flag) then
                return 0
            end
            -- A camera-bound native spawn doesn't give us an entity to tag.
            -- The queued Wang callback is already in the generated biome.
            local entity = load(path, x, y)
            if entity ~= nil and entity ~= 0 then
                if M.mark(entity,"wand:"..flag) then
                    GameAddFlagRun(flag)
                    CrossCall("ew_foxy_world_wand_discovered", flag, path, x, y)
                else
                    return 0
                end
            end
            return entity
        end
    end
    EntityLoad, EntityLoadCameraBound = wrap(load), wrap(camera_load)
    local ok, result = pcall(fn, ...)
    EntityLoad, EntityLoadCameraBound = load, camera_load
    if not ok then error(result, 0) end
    return result
end

return M
