-- Noita calls the shop's pickup callback on the player who got the item.
-- We do not intercept or reimplement its wallet/cost logic.
local personal = dofile_once("mods/quant.ew/files/system/shop_slots/personal.lua")
local original_shop_pickup = item_pickup
if type(original_shop_pickup) == "function" then
    function item_pickup(entity, picker, name, ...)
        personal.on_pickup(entity, picker)
        return original_shop_pickup(entity, picker, name, ...)
    end
end
