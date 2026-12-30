-- Backup actual owned wands explicitly; the native full-player serializer can
-- preserve a body while losing an active inventory child. This is death-only,
-- not a periodic inventory rollback and never uses mutable ghost equipment.
local M={}
local prefix="ew_foxy_death_wands_v1_"
local legacy="ew_foxy_ghost_wands_v2"
local function alive(e) return type(e)=="number" and e~=0 and EntityGetIsAlive(e) end
local function comp(e,kind)
    if not alive(e) then return end
    local c=EntityGetFirstComponentIncludingDisabled(e,kind)
    if c and c~=0 then return c end
end
local function value(c,k)
    if not c then return end
    local ok,a,b=pcall(ComponentGetValue2,c,k)
    if ok then return a,b end
end
local function obj(c,o,k)
    if not ComponentObjectGetValue2 then return end
    local ok,a=pcall(ComponentObjectGetValue2,c,o,k)
    if ok then return a end
end
local function is_wand(e) return value(comp(e,"AbilityComponent"),"use_gun_script")==true end
local function codec() return dofile_once("mods/quant.ew/files/resource/base64.lua") end
local function inventory(player,name)
    for _,e in ipairs(EntityGetAllChildren(player) or {}) do
        if alive(e) and EntityGetName(e)==name then return e end
    end
end
local groups={q="inventory_quick",f="inventory_full"}
local function each_wand(player,visit,strict)
    local seen={}
    local function add(e,g)
        if seen[e] or not alive(e) or EntityGetRootEntity(e)~=player or not is_wand(e) then return end
        local c=comp(e,"ItemComponent")
        local x,y=value(c,"inventory_slot")
        if c and type(x)=="number" and type(y)=="number" then
            seen[e]=true
            visit(e,g,x,y)
        elseif strict then
            error("owned wand has no valid inventory slot")
        end
    end
    for _,g in ipairs({"q","f"}) do
        local inv=inventory(player,groups[g])
        if inv then for _,e in ipairs(EntityGetAllChildren(inv) or {}) do add(e,g) end end
    end
    -- Some engine equip/polymorph frames expose the active wand separately
    -- from the quick inventory container. It is still an owned item.
    local inv2=comp(player,"Inventory2Component")
    local active=value(inv2,"mActiveItem")
    if not active or active==0 then active=value(inv2,"mActualActiveItem") end
    if active and active~=0 then add(active,"q") end
    local actual=value(inv2,"mActualActiveItem")
    if actual and actual~=0 then add(actual,"q") end
    for _,e in ipairs(GameGetAllInventoryItems(player) or {}) do
        if not seen[e] then
            local g=value(comp(e,"ItemComponent"),"preferred_inventory")=="FULL" and "f" or "q"
            add(e,g)
        end
    end
end
local function atom(x)
    local s=tostring(x)
    return #s..":"..s
end
local function stock_identity(e)
    for _,c in ipairs(EntityGetComponentIncludingDisabled(e,"VariableStorageComponent") or {}) do
        if value(c,"name")=="foxy_ew_personal_identity_v3" then return value(c,"value_string") end
    end
end
local function signature(wand)
    if not is_wand(wand) then return end
    local a=comp(wand,"AbilityComponent")
    local out={atom(stock_identity(wand))}
    for _,k in ipairs({"mana_max","mana_charge_speed","item_recoil_recovery_speed","item_recoil_max"}) do
        out[#out+1]=atom(value(a,k))
    end
    for _,k in ipairs({"deck_capacity","actions_per_round","reload_time","shuffle_deck_when_empty"}) do
        out[#out+1]=atom(obj(a,"gun_config",k))
    end
    for _,k in ipairs({"fire_rate_wait","spread_degrees","speed_multiplier"}) do
        out[#out+1]=atom(obj(a,"gunaction_config",k))
    end
    local cards={}
    local function collect(parent)
        for _,e in ipairs(EntityGetAllChildren(parent) or {}) do
            if alive(e) then
                local action=comp(e,"ItemActionComponent")
                local item=comp(e,"ItemComponent")
                if action and item then
                    local x,y=value(item,"inventory_slot")
                    cards[#cards+1]=atom(x)..atom(y)..atom(value(action,"action_id"))
                        ..atom(value(item,"uses_remaining"))..atom(value(item,"permanently_attached"))..atom(value(item,"is_frozen"))..atom(stock_identity(e))
                else collect(e) end
            end
        end
    end
    collect(wand);table.sort(cards)
    out[#out+1]=atom(#cards);out[#out+1]=table.concat(cards)
    return table.concat(out,"|")
end
M.signature=signature
local function count()
    local n=tonumber(GlobalsGetValue(prefix.."count",""))
    if n and n>=0 and n%1==0 and n<=256 then return n end
end
function M.clear()
    local n=count() or 0
    GlobalsSetValue(prefix.."count","")
    for i=1,n do GlobalsSetValue(prefix..i,"") end
    GlobalsSetValue(legacy,"")
end
function M.capture(player)
    -- Replace manifest only after the new complete snapshot exists.
    M.clear()
    local records={}
    local c=codec()
    local inv2=comp(player,"Inventory2Component")
    local active=value(inv2,"mActiveItem")
    if not active or active==0 then active=value(inv2,"mActualActiveItem") end
    local wand_state=dofile_once("mods/quant.ew/files/system/entity_sync_helper/wand_state.lua")
    local ok,err=pcall(function()
        assert(alive(player) and inv2 and inventory(player,groups.q) and inventory(player,groups.f),
            "missing original inventory")
        each_wand(player,function(e,g,x,y)
            if not EntityHasTag(e,"ew_foxy_ghost_wand") then
                -- In an actual player's inventory the procedural generation is finished.
                wand_state.prepare(e,true)
                local data=util.serialize_entity(e)
                assert(type(data)=="string" and #data>0,"empty death wand backup")
                records[#records+1]=string.format("%s,%d,%d,%d:%s:%s",g,x,y,e==active and 1 or 0,
                    c.encode(signature(e)),c.encode(data))
            end
        end,true)
        assert(#records<=256,"too many wands")
        for i,v in ipairs(records) do
            GlobalsSetValue(prefix..i,v)
            assert(GlobalsGetValue(prefix..i,"")==v,"incomplete death wand backup")
        end
        GlobalsSetValue(prefix.."count",tostring(#records))
        assert(count()==#records,"incomplete death wand manifest")
    end)
    if not ok then
        M.clear()
        print("EW death wands: snapshot failed: "..tostring(err))
        return false
    end
    return true
end

local function read()
    local c=codec();local records={};local n=count()
    if n then
        for i=1,n do
            local raw=GlobalsGetValue(prefix..i,"")
            local g,x,y,a,sg,e=raw:match("^([qf]),(%-?%d+),(%-?%d+),([01]):([^:]+):(.+)$")
            assert(e,"invalid death wand backup")
            records[#records+1]={g=g,x=tonumber(x),y=tonumber(y),active=a=="1",sig=c.decode(sg),data=c.decode(e)}
        end
        return records,true
    end
    -- Older in-flight heart/ghost saves already have individual v2 wands.
    -- Legacy backup covers only quick wands; do not delete full inventory items.
    local data=GlobalsGetValue(legacy,"")
    if data:sub(1,2)~="v2" then return nil end
    for line in data:gmatch("[^\n]+") do
        local x,y,a,e=line:match("^(%-?%d+),(%-?%d+),([01]):(.+)$")
        if e then records[#records+1]={g="q",x=tonumber(x),y=tonumber(y),active=a=="1",data=c.decode(e)} end
    end
    return records,false
end

local function safe_destroy(e,before_detach)
    if not alive(e) then return end
    if before_detach then before_detach(e) end
    for _,child in ipairs(EntityGetAllChildren(e) or {}) do safe_destroy(child,before_detach) end
    for _,lua in ipairs(EntityGetComponentIncludingDisabled(e,"LuaComponent") or {}) do
        if lua and lua~=0 then
            ComponentSetValue2(lua,"execute_on_removed",false)
            EntitySetComponentIsEnabled(e,lua,false)
        end
    end
    local up=comp(e,"ItemPickUpperComponent")
    if up then ComponentSetValue2(up,"drop_items_on_death",false) end
    local par=EntityGetParent(e)
    if par and par~=0 then EntityRemoveFromParent(e) end
    if ewext and ewext.notrack then ewext.notrack(e) end
    EntityKill(e)
end
M.safe_destroy=safe_destroy

-- The real original inventory is already archived. Suppress engine death loot
-- from its old body, so restored copies cannot conflict with a duplicate drop.
function M.retire_originals(player)
    local up=comp(player,"ItemPickUpperComponent")
    if up then ComponentSetValue2(up,"drop_items_on_death",false) end
    if count()==nil then return end
    local old={}
    each_wand(player,function(e) old[#old+1]=e end)
    local stock=dofile_once("mods/quant.ew/files/system/shop_slots/stock.lua")
    local state=dofile_once("mods/quant.ew/files/system/entity_sync_helper/wand_state.lua")
    local function retire(e)
        state.retire(e)
        stock.retire_original(e)
    end
    for _,e in ipairs(old) do safe_destroy(e,retire) end
end

local function clean_sync(e)
    if not alive(e) then return end
    if ewext and ewext.notrack then ewext.notrack(e) end
    -- A deserialized owned item is a new local entity. The native spawn
    -- scanner treats ew_des with an absent or stale gid as a duplicate.
    if EntityHasTag(e,"ew_des") then EntityRemoveTag(e,"ew_des") end
    for _,c in ipairs(EntityGetComponentIncludingDisabled(e,"VariableStorageComponent") or {}) do
        if value(c,"name")=="ew_gid_lid" then EntityRemoveComponent(e,c) end
    end
    for _,child in ipairs(EntityGetAllChildren(e) or {}) do clean_sync(child) end
end

M.clean_sync=clean_sync

local function attach(e,player,inv,record)
    if not alive(e) or not alive(inv) then return false end
    local item=comp(e,"ItemComponent")
    if not item then return false end
    local parent=EntityGetParent(e)
    if parent~=inv then
        if parent and parent~=0 then EntityRemoveFromParent(e) end
        EntityAddChild(inv,e)
    end
    if EntityGetParent(e)~=inv or EntityGetRootEntity(e)~=player then return false end
    ComponentSetValue2(item,"has_been_picked_by_player",true)
    ComponentSetValue2(item,"inventory_slot",record.x,record.y)
    EntitySetComponentsWithTagEnabled(e,"enabled_in_world",false)
    EntitySetComponentsWithTagEnabled(e,"enabled_in_hand",false)
    EntitySetComponentsWithTagEnabled(e,"enabled_in_inventory",true)
    local ability=comp(e,"AbilityComponent")
    if ability then
        ComponentSetValue2(ability,"mNextFrameUsable",0)
        ComponentSetValue2(ability,"mCastDelayStartFrame",0)
        ComponentSetValue2(ability,"mReloadNextFrameUsable",0)
    end
    local em=comp(e,"SpriteParticleEmitterComponent")
    if em then EntitySetComponentIsEnabled(e,em,false) end
    clean_sync(e)
    -- Keep stock identity, claimed flags and typed spell properties; only
    -- native network entity IDs are invalid after deserialization.
    return true
end

function M.rebind(player)
    local stock=dofile_once("mods/quant.ew/files/system/shop_slots/stock.lua")
    if not stock or not stock.rebind_archived then return end
    local function walk(e)
        local ok,err=pcall(stock.rebind_archived,e,player)
        if not ok then print("EW death wands: stock rebind failed: "..tostring(err)) end
        for _,child in ipairs(EntityGetAllChildren(e) or {}) do
            if alive(child) then walk(child) end
        end
    end
    each_wand(player,function(e) walk(e) end)
end

function M.restore(player)
    local clones={}
    local ok,active,had_backup=pcall(function()
        local records,all=read()
        if records==nil then return nil,false end -- pre-backup save; preserve native body
        local existing,chosen={},{}
        each_wand(player,function(e,g,x,y) existing[#existing+1]={e=e,g=g,x=x,y=y,sig=signature(e)} end)
        -- A legacy interrupted capture can contain an empty manifest beside
        -- a non-empty serialized body. Never silently delete the entire bag.
        if all and #records==0 and #existing>0 then
            error("empty manifest conflicts with the archived wands")
        end
        local selected
        local x,y=EntityGetTransform(player)
        local wand_state=dofile_once("mods/quant.ew/files/system/entity_sync_helper/wand_state.lua")
        for _,r in ipairs(records) do
            local inv=assert(inventory(player,groups[r.g]),"restore inventory missing")
            local clone=nil
            -- The legacy snapshot had no fingerprint. Decode first so we can match
            -- an already restored wand instead of cloning it twice.
            if not r.sig then
                clone=util.deserialize_entity(r.data,x,y)
                clones[#clones+1]=clone
                assert(alive(clone) and is_wand(clone),"legacy death wand invalid")
                r.sig=signature(clone)
            end
            local best
            for _,v in ipairs(existing) do
                if not chosen[v.e] and v.sig==r.sig and (not best or (v.g==r.g and v.x==r.x and v.y==r.y)) then
                    best=v
                    if v.g==r.g and v.x==r.x and v.y==r.y then break end
                end
            end
            if best then
                r.e=best.e
                if alive(clone) then safe_destroy(clone) end
            else
                if not clone then
                    clone=util.deserialize_entity(r.data,x,y)
                    clones[#clones+1]=clone
                end
                assert(alive(clone) and is_wand(clone),"death wand copy invalid")
                wand_state.prepare(clone,true)
                assert(signature(clone)==r.sig,"death wand spell/stats mismatch")
                r.e=clone
            end
            chosen[r.e]=true
            r.inv=inv
            if r.active then selected=r.e end
        end
        -- Only touch the restored scratch body; original death snapshot and
        -- current ghost/heart remain intact until every replacement validates.
        for _,r in ipairs(records) do
            assert(attach(r.e,player,r.inv,r),"cannot reattach death wand")
        end
        for _,v in ipairs(existing) do
            if not chosen[v.e] and (all or v.g=="q") then safe_destroy(v.e) end
        end
        return selected,true
    end)
    if not ok then
        for _,e in ipairs(clones) do if alive(e) then safe_destroy(e) end end
        print("EW death wands: restore failed: "..tostring(active))
        return false,nil,true
    end
    return true,active,had_backup
end
return M
