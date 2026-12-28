-- Only vanilla Holy Mountain shop slots, not loose loot or ordinary shops.
local personal = dofile_once("mods/quant.ew/files/system/shop_slots/personal.lua")
local original_spawn = spawn_all_shopitems
if type(original_spawn) == "function" then
    function spawn_all_shopitems(x, y, ...)
        local old_item, old_wand = generate_shop_item, generate_shop_wand
        local is_personal = personal.enabled()
        local function wrap(fn)
            return function(sx, sy, ...)
                local slot = is_personal and personal.slot(sx, sy) or nil
                if slot ~= nil and personal.was_stocked(slot) then
                    return nil
                end
                local entity = fn(sx, sy, ...)
                if entity ~= nil and entity ~= 0 then
                    EntityAddComponent2(entity, "VariableStorageComponent", {
                        _tags = "ew_synced_var",
                        name = "foxy_ew_shop_slot",
                        value_string = tostring(sx) .. ":" .. tostring(sy),
                    })
                    if slot ~= nil then
                        personal.mark_private(entity, slot, sx, sy)
                    end
                end
                return entity
            end
        end
        generate_shop_item, generate_shop_wand = wrap(old_item), wrap(old_wand)
        local ok, result = pcall(original_spawn, x, y, ...)
        generate_shop_item, generate_shop_wand = old_item, old_wand
        if not ok then
            error(result)
        end
        return result
    end
end
