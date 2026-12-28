-- EW's native chest replay invokes the same vanilla reward callback once on
-- every current peer (later for distant players). Exclude its wand rewards
-- from DES until actual pickup, just like local world wand spots. Never alter
-- the vanilla loot table, so a chest with no wand does not gain a wand.
local M = {}
local personal = dofile_once("mods/quant.ew/files/system/shop_slots/personal.lua")
local spawner = dofile_once("mods/quant.ew/files/system/world_wands/spawn.lua")
local is_wand = dofile_once("mods/quant.ew/files/system/world_wands/assets.lua")
local stock = dofile_once("mods/quant.ew/files/system/shop_slots/stock.lua")

local function once_key(entity)
    local file = EntityGetFilename(entity)
    if type(file) ~= "string" or #file > 180 then return end
    local x, y = EntityGetTransform(entity)
    local seed = EntityGetFirstComponent(entity, "PositionSeedComponent")
    if seed and seed ~= 0 then
        local sx = tonumber(ComponentGetValue(seed, "pos_x"))
        local sy = tonumber(ComponentGetValue(seed, "pos_y"))
        if sx and sy and not (sx == -1 and sy == -1) then x,y=sx,sy end
    end
    if type(x) ~= "number" or type(y) ~= "number" or x ~= x or y ~= y then return end
    -- Keep asset path and the original position seed (preserved by native
    -- ChestOpen/SpawnOnce), never a process-local entity ID or current frame.
    return "ew_foxy_chest_personal_v2_" .. file:gsub("[^%w_]", "_") .. "_" .. personal.slot(x, y)
end

function M.open(original, entity, replay)
    local private = personal.enabled()
    if not private and not replay then return original(entity) end
    local replica = replay and EntityHasTag(entity, "ew_foxy_chest_replica")
    local before = (private or replica) and type(EntitiesGetMaxID)=="function" and EntitiesGetMaxID()
    local key = once_key(entity)
    if key and GameHasFlagRun(key) then return end
    if key then GameAddFlagRun(key) end
    local load, camera_load = EntityLoad, EntityLoadCameraBound
    local ordinal,dummies=0,{}
    local function wrap(fn)
        return function(file, x, y, ...)
            if private and is_wand(file) then
                -- The chest callback expects an entity (it later offsets its
                -- transform from the generation seed). Preserve that behavior.
                ordinal=ordinal+1
                local origin="chest:"..(key or personal.slot(x,y))..":"..ordinal
                if stock.was_claimed(origin) and type(EntityCreateNew)=="function" then
                    -- Vanilla moves each returned ID; a harmless temporary ID
                    -- keeps its code valid when the reward was already claimed.
                    local dummy=EntityCreateNew();dummies[#dummies+1]=dummy;return dummy
                end
                local item = load(file, x, y, ...)
                if item and item ~= 0 then spawner.mark(item,origin) end
                return item
            end
            return fn(file, x, y, ...)
        end
    end
    EntityLoad = wrap(load)
    if type(camera_load) == "function" then EntityLoadCameraBound = wrap(camera_load) end
    local ok, r = pcall(original, entity)
    EntityLoad, EntityLoadCameraBound = load, camera_load
    for _,dummy in ipairs(dummies) do if EntityGetIsAlive(dummy) then EntityKill(dummy) end end
    local last = before and EntitiesGetMaxID()
    if private and before and key then
        spawner.mark_cards(before+1,last,"chest:"..key)
    end
    if replica and before then
        -- The owner publishes shared DES loot once. During the same
        -- synchronous vanilla callback the other clients also produce
        -- personal gold, hearts and (optionally) private wands. Let DES
        -- apply its normal exclusion list, including mod-specific tags.
        for id=before+1,last do
            if EntityGetIsAlive(id) and EntityGetRootEntity(id)==id
                and not EntityHasTag(id, "ew_no_enemy_sync") then
                EntityAddTag(id, "ew_foxy_chest_shadow")
            end
        end
    end
    if not ok then error(r, 0) end
    return r
end

return M
