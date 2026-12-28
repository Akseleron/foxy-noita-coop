local map_scope = dofile_once("mods/quant.ew/files/core/map_scope.lua")
local M = {}
local anchor = dofile_once("mods/quant.ew/files/system/shop_slots/anchor.lua")
local stock = dofile_once("mods/quant.ew/files/system/shop_slots/stock.lua")
local slot_var = "foxy_ew_personal_shop_slot"
local native_exclusion = "ew_no_enemy_sync"
local sold_prefix = "ew_foxy_shop_bought_"
local stocked_prefix = "ew_foxy_shop_stocked_"
local temple_prefix = "ew_foxy_local_shop_generated_"
local ready_flag = "ew_foxy_personal_shops_ready"
local enabled_flag = "ew_foxy_personal_shops"

function M.ready()
    return GameHasFlagRun(ready_flag)
end

function M.enabled()
    return M.ready() and GameHasFlagRun(enabled_flag)
end

function M.slot(x, y)
    return map_scope.tag() .. string.format("%.4f_%.4f", x, y)
end

function M.was_stocked(slot)
    return GameHasFlagRun(stocked_prefix .. slot) or GameHasFlagRun(sold_prefix .. slot) or stock.was_claimed("shop:"..slot)
end

function M.temple_key(x, y)
    return temple_prefix .. M.slot(x, y)
end

function M.claim_temple(x, y)
    local key = M.temple_key(x, y)
    if GameHasFlagRun(key) then
        return false
    end
    GameAddFlagRun(key)
    return true
end

function M.mark_private(entity, slot, x, y)
    if stock.key(entity) then return true end
    local add_exclusion = not EntityHasTag(entity, native_exclusion)
    if not stock.mark(entity,"shop:"..slot,not add_exclusion) then return false end
    EntityAddComponent2(entity, "VariableStorageComponent", {
        name = slot_var, value_string = slot,
        value_bool = add_exclusion,
    })
    GameAddFlagRun(stocked_prefix .. slot)
    if x and y then anchor.attach(entity, x, y) end
    return true
end

function M.enable_shared_drop(entity)
    stock.ensure_throw(entity)
end

function M.on_pickup(entity, picker)
    if not M.enabled() or not EntityHasTag(picker, "player_unit") or EntityHasTag(picker, "ew_client") then return end
    -- Older saves may contain a private slot from before stable identities.
    if not stock.key(entity) then
        for _, c in ipairs(EntityGetComponentIncludingDisabled(entity, "VariableStorageComponent") or {}) do
            if ComponentGetValue2(c, "name") == slot_var then
                local slot = ComponentGetValue2(c, "value_string")
                if type(slot)=="string" and #slot<=64 and slot:match("^-?%d+%.%d+_%-?%d+%.%d+$") then
                    stock.mark(entity,"shop:"..slot,not ComponentGetValue2(c,"value_bool"))
                end
                break
            end
        end
    end
    stock.request_pickup(entity,picker)
end

return M
