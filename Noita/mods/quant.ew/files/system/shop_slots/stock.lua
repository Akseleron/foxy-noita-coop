-- Personal loot has a stable origin slot on each peer. It remains outside
-- native DES while held; only a verified drop turns it into ordinary shared
-- loot. This avoids treating the pickup callback as proof that the engine
-- already moved the item into an inventory (callbacks can precede parenting).
local M={}
local tag="ew_foxy_stock_identity_v3"
local stock_tag="ew_foxy_personal_item"
local owned_tag="ew_foxy_owned_stock_v3"
local exclusion="ew_no_enemy_sync"
local sold_prefix="ew_foxy_item_claimed_v3_"
local released_prefix="ew_foxy_item_released_v3_"
local path="mods/quant.ew/files/system/entity_sync_helper/item_notify.lua"
local pending_pick, pending_drop, canonical={}, {}, {}
local function alive(e) return type(e)=="number" and e~=0 and EntityGetIsAlive(e) end
local function comp(e, kind, t)
    if not alive(e) then return end
    local c
    if t then c=EntityGetFirstComponentIncludingDisabled(e,kind,t)
    else c=EntityGetFirstComponentIncludingDisabled(e,kind) end
    if c and c~=0 then return c end
end
local function root(e) if alive(e) then return EntityGetRootEntity(e) end end
local function me()
    if ctx and type(ctx.my_id)=="string" then return ctx.my_id end
    if type(CrossCall)=="function" then
        local ok,id=pcall(CrossCall,"ew_foxy_stock_owner")
        if ok and type(id)=="string" then return id end
    end
end
local function is_key(s) return type(s)=="string" and #s>0 and #s<241 and not s:find("|",1,true) end
local function get(e)
    local c=comp(e,"VariableStorageComponent",tag)
    if not c then return end
    local text=ComponentGetValue2(c,"value_string")
    if type(text)~="string" then return end
    local owner,key=text:match("^([^|]+)|(.+)$")
    if owner and is_key(key) then return c,owner,key end
end
function M.key(e)
    local _,_,key=get(e); return key
end
function M.was_claimed(key) return is_key(key) and GameHasFlagRun(sold_prefix..key) end
local function remove_if(e,kind,t)
    local c=comp(e,kind,t); if c then EntityRemoveComponent(e,c) end
end
local function ensure_throw(e)
    if not comp(e,"LuaComponent","ew_des_lua") then
        EntityAddComponent2(e,"LuaComponent",{
            _tags="enabled_in_world,enabled_in_hand,enabled_in_inventory,ew_des_lua,ew_remove_on_send",
            script_throw_item=path,
        })
    end
end
M.ensure_throw=ensure_throw
function M.mark(e,key,preserve)
    if not alive(e) or not is_key(key) then return false end
    local owner=me(); if not owner then return false end
    local c,who,old=get(e)
    if c then return who==owner and old==key end
    if M.was_claimed(key) then EntityKill(e);return false end
    if preserve==nil then preserve=EntityHasTag(e,exclusion) end
    local identity=EntityAddComponent2(e,"VariableStorageComponent",{
        -- Deliberately keep this through inventory serialization: remote
        -- inventory replicas can then be recognized if left loose.
        _tags=tag,name="foxy_ew_personal_identity_v3",value_string=owner.."|"..key,
        value_bool=false,value_int=preserve and 1 or 0,
    })
    -- Native creation can fail with a zero ID. Never exclude an ordinary
    -- item from DES or advertise a slot that has no local identity.
    if not identity or identity==0 then return false end
    EntityAddTag(e,tag);EntityAddTag(e,stock_tag);EntityAddTag(e,exclusion)
    ensure_throw(e)
    if type(CrossCall)=="function" then pcall(CrossCall,"ew_foxy_stock_register",e) end
    return true
end
local function local_player(p)
    return alive(p) and not EntityHasTag(p,"ew_client")
        and ((ctx and ctx.my_player and ctx.my_player.entity==p) or (not ctx and EntityHasTag(p,"player_unit")))
end
local function clear_shop(e,key)
    local slot=key:match("^shop:(.+)$")
    if not slot then return end
    GameAddFlagRun("ew_foxy_shop_bought_"..slot)
    local anchor=dofile_once("mods/quant.ew/files/system/shop_slots/anchor.lua")
    anchor.release(e)
    for _,c in ipairs(EntityGetComponentIncludingDisabled(e,"VariableStorageComponent") or {}) do
        local name=ComponentGetValue2(c,"name")
        if name=="foxy_ew_personal_shop_slot" or name=="foxy_ew_shop_slot" then EntityRemoveComponent(e,c) end
    end
end
local function detach_origin(e,c,key)
    -- Do not modify claimed/released run flags for an old ghost clone.
    EntityRemoveComponent(e,c)
    for _,t in ipairs({tag,stock_tag,owned_tag,"ew_foxy_preserve_exclusion"}) do EntityRemoveTag(e,t) end
    if canonical[key]==e then canonical[key]=nil end
    pending_pick[e]=nil;pending_drop[e]=nil
end

function M.rebind_archived(e,player)
    local c,owner,key=get(e)
    if not c or owner~=me() or not local_player(player) or root(e)~=player then return end
    if EntityHasTag(e,"ew_foxy_ghost_wand") then detach_origin(e,c,key);return end
    -- An archived real wand was definitely held at death. A pre-fix ghost copy
    -- could falsely mark its source released. Keep durable flags and restore the
    -- actual wand as ordinary inventory rather than deleting it on next scan.
    if GameHasFlagRun(released_prefix..key) then
        local preserve=ComponentGetValue2(c,"value_int")==1
        detach_origin(e,c,key)
        if not preserve then EntityRemoveTag(e,exclusion) end
        return
    end
    local other=canonical[key]
    if other and other~=e and alive(other) then
        if EntityHasTag(other,"ew_foxy_ghost_wand") then
            local oc,_,okey=get(other)
            if oc then detach_origin(other,oc,okey) end
        elseif root(other)==player then
            -- Duplicate source in restored body: keep the previously bound item.
            return
        else
            -- No legitimate living object may claim this archived identity at
            -- the same time. Do not delete the other object or change run flags.
            local preserve=ComponentGetValue2(c,"value_int")==1
            detach_origin(e,c,key)
            if not preserve then EntityRemoveTag(e,exclusion) end
            return
        end
    end
    if not ComponentGetValue2(c,"value_bool") then
        ComponentSetValue2(c,"value_bool",true)
        if not M.was_claimed(key) then GameAddFlagRun(sold_prefix..key) end
        clear_shop(e,key)
        EntityRemoveTag(e,stock_tag);EntityAddTag(e,owned_tag)
    end
    canonical[key]=e
    ensure_throw(e)
end

local function confirm(e, player, verified_drop)
    local c,owner,key=get(e)
    if c and EntityHasTag(e,"ew_foxy_ghost_wand") then detach_origin(e,c,key);return false end
    if not c or owner~=me() or not local_player(player) then return false end
    if not verified_drop and root(e)~=player then return false end
    if GameHasFlagRun(released_prefix..key) then EntityKill(e);return false end
    local acquired=ComponentGetValue2(c,"value_bool")
    local other=canonical[key]
    if other and other~=e and alive(other) then
        -- Drop removes the origin before broadcasting, so two live items with
        -- the same acquired origin are never intentional distinct copies.
        EntityKill(e);return false
    end
    if not acquired and M.was_claimed(key) then EntityKill(e);return false end
    canonical[key]=e
    if not M.was_claimed(key) then GameAddFlagRun(sold_prefix..key) end
    if not acquired then
        ComponentSetValue2(c,"value_bool",true)
        print("EW personal loot claimed: "..key)
        clear_shop(e,key)
        EntityRemoveTag(e,stock_tag)
        EntityRemoveTag(e,"ew_foxy_preserve_exclusion")
        EntityAddTag(e,owned_tag)
        EntityAddTag(e,exclusion)
        remove_if(e,"LuaComponent","ew_foxy_world_wand")
    end
    ensure_throw(e)
    return true
end
-- Engine callbacks may execute before parenting; only confirm when we can see
-- the actual local inventory root. Retry transient callbacks for 30 frames.
function M.pickup(e,player)
    local c,owner,key=get(e)
    if c and EntityHasTag(e,"ew_foxy_ghost_wand") then detach_origin(e,c,key);return true end
    if not c or owner~=me() or not local_player(player) then return false end
    if root(e)==player then return confirm(e,player,false) end
    pending_pick[e]={player=player,deadline=GameGetFrameNum()+30}
    return true
end
function M.request_pickup(e,player)
    if ctx and ctx.my_player then return M.pickup(e,player) end
    if type(CrossCall)=="function" then
        local ok,result=pcall(CrossCall,"ew_foxy_stock_pickup",e,player)
        return ok and result or false
    end
    return false
end
-- Dismantling an archived inventory is not a player throw. Between
-- RemoveFromParent and the end-of-step kill a scan can still see a living
-- world root. Cancel only this entity's transient handles; keep its identity
-- component and every durable flag for escrow's independent verification.
local retiring_frame,retiring
function M.retire_original(e)
    local c,owner,key=get(e)
    if not c or owner~=me() then return end
    local frame=GameGetFrameNum()
    if retiring_frame~=frame then retiring_frame,retiring=frame,{} end
    retiring[e]=c
    pending_pick[e],pending_drop[e]=nil,nil
    if canonical[key]==e then canonical[key]=nil end
end
local function is_retiring(e,c)
    return retiring and retiring[e]==c and retiring_frame==GameGetFrameNum()
end
function M.drop(e)
    local c,owner,id=get(e)
    if not c then return false end
    if EntityHasTag(e,"ew_foxy_ghost_wand") then detach_origin(e,c,id);return true end
    if is_retiring(e,c) then return true end
    if owner~=me() then return true end -- a remote inventory replica never publishes
    local player=ctx and ctx.my_player and ctx.my_player.entity
    if not local_player(player) then return true end
    pending_drop[e]={player=player,deadline=GameGetFrameNum()+30}
    return true
end
local function retire_nested_stock(e,player)
    for _,child in ipairs(EntityGetAllChildren(e) or {}) do
        local c,owner,key=get(child)
        if c and owner==me() and not is_retiring(child,c) then
            -- A spell embedded in a wand is part of the wand's current deck,
            -- not separate stock. Retire its original slot without sending a
            -- separate DES throw; the parent wand snapshot owns all children.
            if not M.was_claimed(key) then GameAddFlagRun(sold_prefix..key) end
            clear_shop(child,key)
            GameAddFlagRun(released_prefix..key)
            local preserve=ComponentGetValue2(c,"value_int")==1
            EntityRemoveComponent(child,c)
            EntityRemoveTag(child,tag);EntityRemoveTag(child,stock_tag)
            EntityRemoveTag(child,owned_tag);EntityRemoveTag(child,"ew_foxy_preserve_exclusion")
            if not preserve then EntityRemoveTag(child,exclusion) end
            canonical[key]=nil;pending_pick[child]=nil;pending_drop[child]=nil
        end
        retire_nested_stock(child,player)
    end
end
local function real_drop(e,player)
    local c,owner,key=get(e)
    if not c or owner~=me() or root(e)~=e or is_retiring(e,c) then return end
    if EntityHasTag(e,"ew_foxy_ghost_wand") then detach_origin(e,c,key);return end
    if not ComponentGetValue2(c,"value_bool") then
        -- A pickup+throw in the same frame can skip the next inventory scan.
        -- The native throw callback and picked flag together establish the
        -- local transaction, not a mere attempt to buy an unheld item.
        local item=comp(e,"ItemComponent")
        if not item or not ComponentGetValue2(item,"has_been_picked_by_player") then return end
        if not confirm(e,player,true) then return end
        c,owner,key=get(e)
        if not c then return end
    end
    local preserve=ComponentGetValue2(c,"value_int")==1
    retire_nested_stock(e,player)
    ComponentSetValue2(c,"value_bool",true)
    GameAddFlagRun(released_prefix..key)
    EntityRemoveComponent(e,c)
    EntityRemoveTag(e,tag);EntityRemoveTag(e,stock_tag);EntityRemoveTag(e,owned_tag)
    EntityRemoveTag(e,"ew_foxy_preserve_exclusion")
    canonical[key]=nil;pending_pick[e]=nil;pending_drop[e]=nil
    if not preserve then
        EntityRemoveTag(e,exclusion)
        print("EW personal loot released as shared drop: "..key)
        -- Only now is the item ordinary shared loot. The main native helper
        -- receives the confirmed, unparented world entity.
        if type(CrossCall)=="function" then CrossCall("ew_thrown",e) end
    end
end
local function inventory_scan(player)
    if not local_player(player) or type(GameGetAllInventoryItems)~="function" then return end
    for _,e in ipairs(GameGetAllInventoryItems(player) or {}) do
        if alive(e) then
            if get(e) then confirm(e,player,false) end
            if type(EntityGetAllChildren)=="function" then
                for _,child in ipairs(EntityGetAllChildren(e) or {}) do
                    if get(child) then confirm(child,player,false) end
                end
            end
        end
    end
end
local function cleanup(player)
    local owner=me(); if not owner or type(EntityGetWithTag)~="function" then return end
    local loose={}
    for _,e in ipairs(EntityGetWithTag(tag) or {}) do
        local c,who,key=get(e)
        if c and EntityHasTag(e,"ew_foxy_ghost_wand") then
            detach_origin(e,c,key)
        elseif c and root(e)==e and not pending_drop[e] and not is_retiring(e,c) then
            if who~=owner or GameHasFlagRun(released_prefix..key) or (M.was_claimed(key) and not ComponentGetValue2(c,"value_bool")) then
                -- This is a stale unclaimed source or an orphan of a remote
                -- inventory snapshot. Never delete another peer's held item.
                EntityKill(e)
            elseif not ComponentGetValue2(c,"value_bool") then
                -- At most one unclaimed world instance per source slot.
                local prev=loose[key]
                if prev and alive(prev) then EntityKill(e) else loose[key]=e end
            elseif canonical[key] and canonical[key]~=e and alive(canonical[key]) then
                -- Acquired snapshots can also be orphaned, including after
                -- reconnect. The actual held instance is canonical.
                EntityKill(e)
            elseif canonical[key]==e then
                -- Fallback for an inventory release that bypassed the throw
                -- callback: this exact entity was already observed held by
                -- the local player. Root is now the world, so sharing is safe.
                real_drop(e,player)
            end
        end
    end
    for key,e in pairs(canonical) do if not alive(e) then canonical[key]=nil end end
end
function M.prepare_shared_drop(e)
    if alive(e) and root(e)==e then retire_nested_stock(e,ctx and ctx.my_player and ctx.my_player.entity) end
end
function M.update()
    local player=ctx and ctx.my_player and ctx.my_player.entity
    if not local_player(player) then return end
    local now=GameGetFrameNum()
    if retiring and retiring_frame~=now then retiring_frame,retiring=nil,nil end
    -- Before cleanup, discover pickups even if the item callback did not run.
    if next(pending_pick) or now%5==1 then inventory_scan(player) end
    for e,p in pairs(pending_pick) do
        if not alive(e) or now>p.deadline then pending_pick[e]=nil
        elseif root(e)==p.player then confirm(e,p.player,false);pending_pick[e]=nil end
    end
    for e,d in pairs(pending_drop) do
        if not alive(e) or now>d.deadline then pending_drop[e]=nil
        elseif root(e)==e then real_drop(e,d.player);pending_drop[e]=nil end
    end
    if now%5==1 then cleanup(player) end
end
function M.reset()
    pending_pick,pending_drop,canonical={},{},{}
    retiring_frame,retiring=nil,nil
end
function M.register_calls()
    util.add_cross_call("ew_foxy_stock_owner",function() return ctx.my_id end)
    util.add_cross_call("ew_foxy_stock_register",function(e)
        if alive(e) and ewext and ewext.notrack then ewext.notrack(e) end
    end)
    util.add_cross_call("ew_foxy_stock_pickup",M.pickup)
    util.add_cross_call("ew_foxy_stock_throw",M.drop)
    util.add_cross_call("ew_foxy_stock_prepare_shared_drop",M.prepare_shared_drop)
end
return M
