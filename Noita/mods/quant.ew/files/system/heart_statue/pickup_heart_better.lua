local original_pickup = item_pickup
local record = dofile("mods/quant.ew/files/system/heart_statue/revive_pickup.lua")
function item_pickup(item,picker,...)
    if not record(item,picker,2) then return end
    return original_pickup(item,picker,...)
end
