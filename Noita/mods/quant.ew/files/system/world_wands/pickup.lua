local stock=dofile_once("mods/quant.ew/files/system/shop_slots/stock.lua")
local personal=dofile_once("mods/quant.ew/files/system/shop_slots/personal.lua")
function item_pickup(item,picker)
    if not EntityHasTag(picker,"player_unit") or EntityHasTag(picker,"ew_client") then return end
    if not stock.key(item) and EntityHasTag(item,"ew_foxy_personal_item") then
        -- Migrate old private world wands on first pickup. Their old spawn
        -- flags already prevent replay; new generation has stable slot IDs.
        local x,y=EntityGetTransform(item)
        local seed=EntityGetFirstComponentIncludingDisabled(item,"PositionSeedComponent")
        if seed and seed~=0 then
            x=tonumber(ComponentGetValue2(seed,"pos_x")) or x
            y=tonumber(ComponentGetValue2(seed,"pos_y")) or y
        end
        local file=EntityGetFilename(item) or "wand"
        if x and y then
            local key="legacy_wand:"..file:gsub("[^%w_]","_")..":"..personal.slot(x,y)
            stock.mark(item,key,EntityHasTag(item,"ew_foxy_preserve_exclusion"))
        end
    end
    stock.request_pickup(item,picker)
end
