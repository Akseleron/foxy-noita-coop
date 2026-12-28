-- Inventory snapshots are not allowed to reattach a just-released statue.
local M = {}
local state = {}

function M.release(item, carrier, peer)
    if not item or item == 0 then return end
    state[item] = { released = true, peer = peer }
    local inv = carrier and carrier ~= 0 and EntityGetIsAlive(carrier)
        and EntityGetFirstComponentIncludingDisabled(carrier, "Inventory2Component")
    if inv and inv ~= 0 then
        for _, field in ipairs({ "mActiveItem", "mActualActiveItem" }) do
            if ComponentGetValue2(inv, field) == item then ComponentSetValue2(inv, field, 0) end
        end
        ComponentSetValue2(inv, "mForceRefresh", true)
    end
end

-- A carrier may die, polymorph, disconnect or leave before issuing any throw.
-- Detach real peer entities before their parent is serialized/killed. Do not
-- spawn duplicates or arm a revival: this is a forced inventory release.
function M.drop_carried(carrier,peer)
    if not carrier or carrier==0 or not EntityGetIsAlive(carrier) then return 0 end
    local x,y=EntityGetTransform(carrier)
    if type(x)~="number" or type(y)~="number" then return 0 end
    local dropped={}
    for id,p in pairs(ctx.players or {}) do
        local item=p.entity
        if id~=peer and item and item~=0 and item~=carrier and EntityGetIsAlive(item)
            and EntityHasTag(item,"heart_statue") then
            local root=EntityGetRootEntity(item)
            -- Reliable pickup can precede inventory parenting. Also cancel
            -- logical carry claims so late snapshots cannot hide this heart.
            if root==carrier or (root==item and M.was_carried_by(item,peer)) then
                dropped[#dropped+1]={id=id,p=p,item=item}
            end
        end
    end
    -- Keep spreading deterministic for all replicas. No new entities are created.
    table.sort(dropped,function(a,b)return tostring(a.id)<tostring(b.id)end)
    for index,entry in ipairs(dropped) do
        local item=entry.item
        M.release(item,carrier,peer)
        local parent=EntityGetParent(item)
        if parent and parent~=0 then EntityRemoveFromParent(item) end
        if EntityGetIsAlive(item) then
            EntitySetComponentsWithTagEnabled(item,"enabled_in_hand",false)
            EntitySetComponentsWithTagEnabled(item,"enabled_in_inventory",false)
            EntitySetComponentsWithTagEnabled(item,"enabled_in_world",true)
            -- Nearby separation without launching a heart through a wall/temple.
            local offset=(index-(#dropped+1)/2)*4
            local dx=x+offset
            if offset~=0 and RaytracePlatforms and RaytracePlatforms(x,y,dx,y) then dx=x end
            EntitySetTransform(item,dx,y-2,0)
            EntityRemoveTag(item,"ew_hs_moving")
            local running=entry.p.heart_statue_running_data
            if running then running.running_start_frame=GameGetFrameNum()+180 end
            if entry.p==ctx.my_player then
                local revive=dofile_once("mods/quant.ew/files/system/heart_statue/revive_rules.lua")
                revive.disarm(item)
            end
        end
    end
    return #dropped
end

-- A welcome/reconnect broadcasts full polymorph snapshots to existing peers.
-- Replacing the same heart representation must retain the local, validated
-- inventory attachment and release bit instead of inventing a world copy.
function M.replace_statue(old,new)
    if not old or old==0 or not EntityGetIsAlive(old) or not EntityHasTag(old,"heart_statue") then return false end
    local same=new and new~=0 and EntityGetIsAlive(new) and EntityHasTag(new,"heart_statue")
    local previous=state[old]
    local parent=EntityGetParent(old)
    local carrier=EntityGetRootEntity(old)
    local carrier_data=carrier and carrier~=old and carrier~=0 and player_fns.get_player_data_by_local_entity_id(carrier)
    local valid_carrier=carrier_data and not carrier_data.dc and carrier_data.entity==carrier
        and EntityGetIsAlive(carrier) and parent and parent~=0 and EntityGetIsAlive(parent)
        and not EntityHasTag(carrier,"heart_statue") and not EntityHasTag(carrier,"ew_notplayer")
    if same and valid_carrier and not M.blocked(old,carrier_data.peer_id) then
        local old_ic=EntityGetFirstComponentIncludingDisabled(old,"ItemComponent")
        local new_ic=EntityGetFirstComponentIncludingDisabled(new,"ItemComponent")
        local inv=EntityGetFirstComponentIncludingDisabled(carrier,"Inventory2Component")
        local active=false
        EntityRemoveFromParent(old)
        if EntityGetParent(new)~=0 then EntityRemoveFromParent(new) end
        EntityAddChild(parent,new)
        if old_ic and new_ic then
            local sx,sy=ComponentGetValue2(old_ic,"inventory_slot")
            if sx~=nil and sy~=nil then ComponentSetValue2(new_ic,"inventory_slot",sx,sy) end
        end
        EntitySetComponentsWithTagEnabled(new,"enabled_in_world",false)
        EntitySetComponentsWithTagEnabled(new,"enabled_in_hand",false)
        EntitySetComponentsWithTagEnabled(new,"enabled_in_inventory",true)
        if inv then
            for _,field in ipairs({"mActiveItem","mActualActiveItem"}) do
                if ComponentGetValue2(inv,field)==old then ComponentSetValue2(inv,field,new);active=true end
            end
            ComponentSetValue2(inv,"mForceRefresh",true)
        end
        if active and np and np.SetActiveHeldEntity then pcall(np.SetActiveHeldEntity,carrier,new,false,false) end
        state[new]={peer=carrier_data.peer_id}
    else
        -- A true heart->ghost/player transition never stays in the inventory;
        -- neither should an already released heart be reattached by a snapshot.
        if carrier and carrier~=old and carrier~=0 then
            M.release(old,carrier,carrier_data and carrier_data.peer_id or nil)
            if parent and parent~=0 then EntityRemoveFromParent(old) end
            previous=state[old]
        end
        if same then state[new]=previous end
    end
    state[old]=nil
    return same and valid_carrier and EntityGetRootEntity(new)==carrier or false
end

function M.is_carried(item)
    local s=state[item]
    return s ~= nil and not s.released
end

function M.was_carried_by(item, peer)
    local s=state[item]
    return s ~= nil and not s.released and s.peer == peer
end

function M.blocked(item, carrier)
    local s = state[item]
    return s ~= nil and (s.released or (carrier ~= nil and s.peer ~= carrier))
end

function M.picked(item, peer)
    -- Every actual pickup has its own reliable message, not just an inventory snapshot.
    if item and peer then state[item] = {peer = peer} end
end

function M.forget(item)
    state[item] = nil
end

return M
