-- Run the local vanilla reward script on its own XML at the recipient's
-- character. Only the temporary carrier is auto-picked. The resulting
-- heart (including a cursed one) or spell remains a physical item.
local catalog=dofile_once("mods/quant.ew/files/system/orb_sync/catalog.lua")
local M={}
local copies={}
local tag=catalog.private_tag

function M.enabled() return GameHasFlagRun("ew_foxy_personal_hp_active") end

function M.reset()
    for _,e in pairs(copies) do
        if EntityGetIsAlive(e) then EntityKill(e) end
    end
    copies={}
end

local function deliver(e)
    local item=EntityGetFirstComponentIncludingDisabled(e,"ItemComponent")
    if not item or item==0 then EntityKill(e);return false end
    EntityAddTag(e,"ew_no_enemy_sync")
    EntityAddTag(e,"ew_foxy_personal_item")
    ComponentSetValue2(item,"enable_orb_hacks",false)
    ComponentSetValue2(item,"auto_pickup",true)
    return true
end

function M.adopt(e,id)
    if not EntityHasTag(e,tag) then return false end
    if not catalog.valid_id(id) then EntityKill(e);return true end
    local old=copies[id]
    if not M.enabled() or catalog.taken(id) or (old and old~=e and EntityGetIsAlive(old)) then
        EntityKill(e)
    elseif e~=old and deliver(e) then
        copies[id]=e
    end
    return true
end

function M.visit(id)
    local e=copies[id]
    if catalog.taken(id) then
        if e and EntityGetIsAlive(e) then EntityKill(e) end
        copies[id]=nil
        return
    end
    local loc=catalog.lookup(id)
    if not loc or not catalog.prepared[loc[4]] then return end
    local player=ctx.my_player
    if not player or player.dc or (player.status and player.status.is_alive==false)
        or GameHasFlagRun("ew_flag_notplayer_active") then return end
    local p=player.entity
    if not p or p==0 or not EntityGetIsAlive(p) or not EntityHasTag(p,"player_unit")
        or EntityHasTag(p,"heart_statue") or EntityHasTag(p,"ew_notplayer")
        or EntityHasTag(p,"polymorphed") or EntityHasTag(p,"polymorphed_player") then return end
    local x,y=EntityGetTransform(p)
    if not x or not y then return end
    if e and EntityGetIsAlive(e) then
        -- A teleport or a save/reload can interrupt the first pickup attempt.
        EntitySetTransform(e,x,y)
        return
    end
    e=EntityLoad(catalog.copy_path(loc[4]),x,y)
    if not e or e==0 then return end
    EntityAddTag(e,tag)
    catalog.stamp(e,id)
    if not deliver(e) then return end
    if ewext and ewext.notrack then ewext.notrack(e) end
    copies[id]=e
end

return M
