-- Proof for a death which EW itself controlled. A periodic live snapshot is
-- never proof that an inventory still belongs to the player after destruction.
local M={}
local prefix="ew_foxy_inventory_escrow_v1_"
local max_items=128
local retiring,consumed,rollback_wait
local function alive(e) return type(e)=="number" and e~=0 and EntityGetIsAlive(e) end
local function comp(e,k)
    if not alive(e) then return end
    local c=EntityGetFirstComponentIncludingDisabled(e,k)
    if c and c~=0 then return c end
end
local function value(c,k)
    if not c then return nil end
    local ok,a,b=pcall(ComponentGetValue2,c,k)
    if ok then return a,b end
end
local function codec() return dofile_once("mods/quant.ew/files/resource/base64.lua") end
local function bitser() return dofile_once("mods/quant.ew/files/lib/bitser.lua") end
local function pack(v) return codec().encode(bitser().dumps(v)) end
local function unpack_value(v) return bitser().loads(codec().decode(v)) end
local function digest(s)
    -- Two independent simple rolling checks plus length, for corruption and
    -- accidental stale archive detection (not a remote trust/security token).
    local a,b=1,0
    for i=1,#s do a=(a+s:byte(i))%65521;b=(b+a)%65521 end
    return tostring(#s)..":"..a..":"..b
end
local function inventory(player)
    local found={}
    for _,e in ipairs(EntityGetAllChildren(player) or {}) do
        if alive(e) then
            local name=EntityGetName(e)
            if name=="inventory_quick" then found.q=e
            elseif name=="inventory_full" then found.f=e end
        end
    end
    return found
end
local function foreign(e)
    return EntityHasTag(e,"heart_statue") or EntityHasTag(e,"ew_peer") or EntityHasTag(e,"ew_client")
        or EntityHasTag(e,"polymorphed_player") or EntityHasTag(e,"egg_item")
        or EntityHasTag(e,"ew_foxy_ghost_wand") or EntityHasTag(e,"ew_foxy_claim_pending")
end
local function item_signature(e,death_wands)
    local ic=comp(e,"ItemComponent")
    if not ic then return nil end
    local wand=value(comp(e,"AbilityComponent"),"use_gun_script")==true
    local action=comp(e,"ItemActionComponent")
    local stock=EntityGetFirstComponentIncludingDisabled(e,"VariableStorageComponent","ew_foxy_stock_identity_v3")
    local material=comp(e,"MaterialInventoryComponent")
    local x,y= value(ic,"inventory_slot")
    local amounts=value(material,"count_per_material_type")
    -- Table order is normalized by preserving numerical array order instead
    -- of relying upon hash iteration or runtime entity/component IDs.
    local parts={tostring(EntityGetFilename(e)),tostring(x),tostring(y),
        tostring(value(ic,"uses_remaining")),tostring(value(ic,"permanently_attached")),
        tostring(value(ic,"is_frozen")),tostring(value(action,"action_id")),
        tostring(value(stock,"value_string")),tostring(value(stock,"value_bool")),
        tostring(wand and death_wands.signature(e)),tostring(value(material,"count"))}
    if type(amounts)=="table" then
        local keys={}; for k in pairs(amounts) do keys[#keys+1]=k end
        table.sort(keys,function(a,b)return tostring(a)<tostring(b) end)
        for _,k in ipairs(keys) do parts[#parts+1]=tostring(k).."="..tostring(amounts[k]) end
    elseif amounts~=nil then parts[#parts+1]=tostring(amounts) end
    return table.concat(parts,"\31"),x,y,wand
end
local function entries(player,death_wands)
    local regs,seen={},{}
    local inv=inventory(player)
    if not inv.q or not inv.f then return nil end
    local active_comp=comp(player,"Inventory2Component")
    local active=value(active_comp,"mActiveItem")
    if not active or active==0 then active=value(active_comp,"mActualActiveItem") end
    local occupied={}
    local function add(e,g)
        if seen[e] then return true end
        if not alive(e) or EntityGetRootEntity(e)~=player or foreign(e) then return false end
        local sig,x,y,wand=item_signature(e,death_wands)
        if not sig or type(x)~="number" or type(y)~="number" then return false end
        -- Noita starts both the wand and consumable quick rows at (0,0).
        -- The full inventory uses a single coordinate space.
        local key=(g=="q" and wand and "w" or g)..":"..x..":"..y
        if occupied[key] then return false end
        occupied[key]=true;seen[e]=true
        regs[#regs+1]={entity=e,g=g,x=x,y=y,signature=sig,active=e==active}
        return #regs<=max_items
    end
    for _,g in ipairs({"q","f"}) do
        for _,e in ipairs(EntityGetAllChildren(inv[g]) or {}) do
            if alive(e) and not add(e,g) then return nil end
        end
    end
    if alive(active) and EntityGetRootEntity(active)==player and not seen[active] then
        if not add(active,"q") then return nil end
    end
    for _,e in ipairs(GameGetAllInventoryItems(player) or {}) do
        if alive(e) and not seen[e] then
            -- Do not adopt a wand's attached spell as a second independent item.
            local root=EntityGetParent(e)
            local nested=false
            while root and root~=0 and root~=player do
                if seen[root] then nested=true;break end
                root=EntityGetParent(root)
            end
            if not nested then
                local g=value(comp(e,"ItemComponent"),"preferred_inventory")=="FULL" and "f" or "q"
                if not add(e,g) then return nil end
            end
        end
    end
    return regs,inv
end
local function clear_rows()
    retiring,consumed,rollback_wait=nil,nil,nil
    local n=tonumber(GlobalsGetValue(prefix.."count","0")) or 0
    GlobalsSetValue(prefix.."commit","")
    GlobalsSetValue(prefix.."count","")
    for i=1,math.min(max_items,n) do GlobalsSetValue(prefix..i,"") end
end
-- Keep negative proof until a new death or a successful restore. Losing
-- certification must not silently turn a current archive into a legacy one.
function M.clear()
    clear_rows()
    GlobalsSetValue(prefix.."requires_commit","")
end
function M.required()
    return GlobalsGetValue(prefix.."requires_commit","")=="1"
        or GlobalsGetValue(prefix.."commit","")~=""
end
function M.prepare(player,archive,scope,death_wands)
    local ok,rec=pcall(function()
        local regs=assert(entries(player,death_wands),"ambiguous inventory ownership")
        local x,y=EntityGetTransform(player)
        for _,r in ipairs(regs) do
            r.data=util.serialize_entity(r.entity)
            assert(type(r.data)=="string" and #r.data>0,"empty item snapshot")
            r.signature=item_signature(r.entity,death_wands)
        end
        local nonce=(tonumber(GlobalsGetValue(prefix.."nonce","0")) or 0)+1
        M.clear()
        local hashes={}
        for i,r in ipairs(regs) do
            local row=pack({g=r.g,x=r.x,y=r.y,signature=r.signature,active=r.active,data=r.data})
            GlobalsSetValue(prefix..i,row)
            hashes[i]=digest(row)
        end
        GlobalsSetValue(prefix.."count",tostring(#regs))
        GlobalsSetValue(prefix.."nonce",tostring(nonce))
        GlobalsSetValue(prefix.."requires_commit","1")
        return {items=regs,player=player,scope=scope,digest=digest(archive),rows=digest(table.concat(hashes,";")),nonce=nonce,x=x,y=y}
    end)
    if ok then return rec end
    M.clear()
end
function M.matches(rec,death_wands)
    if not rec or not alive(rec.player) then return false end
    local ok,match=pcall(function()
        local now=entries(rec.player,death_wands)
        if not now or #now~=#rec.items then return false end
        local byid={}
        for _,r in ipairs(now) do byid[r.entity]=r end
        for _,r in ipairs(rec.items) do
            local item=byid[r.entity]
            if not item or item.g~=r.g or item.x~=r.x or item.y~=r.y or item.signature~=r.signature or item.active~=r.active then return false end
        end
        return true
    end)
    return ok and match==true
end
function M.commit(rec,retired)
    if not rec or not retired or alive(rec.player) then clear_rows(); return false end
    for _,r in ipairs(rec.items) do if alive(r.entity) then clear_rows();return false end end
    GlobalsSetValue(prefix.."commit",pack({scope=rec.scope,digest=rec.digest,rows=rec.rows,nonce=rec.nonce,count=#rec.items,x=rec.x,y=rec.y}))
    return true
end

-- EntityKill marks the body for removal. Noita can report the parent and
-- all inventory children alive until the end of that simulation step.
-- Inspect the originals exactly once on the next step. Waiting until a
-- surviving drop eventually disappears could certify someone else's loot.
function M.defer(rec,retired,frame)
    if not rec or not retired then clear_rows(); return false end
    retiring={rec=rec,frame=frame}
    return true
end
function M.pending()
    return retiring~=nil
end
function M.verify_retirement(frame,scope,dead)
    if not retiring or frame==retiring.frame then return false end
    local rec,previous=retiring.rec,retiring.frame
    retiring=nil
    if tostring(rec.nonce)~=GlobalsGetValue(prefix.."nonce","") then return false end
    if frame~=previous+1 or not dead or rec.scope~=scope
        or rec.digest~=digest(GlobalsGetValue("ew_local_player_dead","")) then
        clear_rows()
        return false
    end
    return M.commit(rec,true)
end
local function read_commit(scope,archive,token)
    if type(archive)~="string" or archive=="" then return nil end
    local ok,rec=pcall(function()
        local r=unpack_value(token)
        assert(type(r)=="table" and r.scope==scope and r.digest==digest(archive))
        assert(tostring(r.nonce)==GlobalsGetValue(prefix.."nonce",""))
        assert(type(r.count)=="number" and r.count>=0 and r.count<=max_items and r.count%1==0
            and tostring(r.count)==GlobalsGetValue(prefix.."count",""))
        r.items={}
        local hashes={}
        for i=1,r.count do
            local row=GlobalsGetValue(prefix..i,"")
            hashes[i]=digest(row)
            local item=unpack_value(row)
            assert(type(item.data)=="string" and type(item.signature)=="string" and (item.g=="q" or item.g=="f"))
            r.items[i]=item
        end
        assert(r.rows==digest(table.concat(hashes,";")))
        return r
    end)
    if ok then return rec end
end
function M.read(scope,archive)
    return read_commit(scope,archive,GlobalsGetValue(prefix.."commit",""))
end
-- Consume before any replacement becomes an authoritative local player.
-- On a validated cleanup rollback, retry may reopen the same transaction.
function M.consume(scope,archive)
    local rec=M.read(scope,archive)
    if not rec then return nil end
    local token=GlobalsGetValue(prefix.."commit","")
    GlobalsSetValue(prefix.."commit","")
    consumed={rec=rec,token=token,frame=GameGetFrameNum and GameGetFrameNum()}
    return rec,token
end
local function reopen(rec,token,cleanup_verified)
    if not cleanup_verified or not rec or type(token)~="string" or token=="" then return false end
    if GlobalsGetValue(prefix.."commit","")~="" or tostring(rec.nonce)~=GlobalsGetValue(prefix.."nonce","") then return false end
    consumed=nil
    GlobalsSetValue(prefix.."commit",token)
    return true
end

function M.rollback(rec,token,cleanup_verified)
    -- An old caller's proof must not unlock a second failed attempt in
    -- the same death episode, even if the persisted token is identical.
    if not consumed or consumed.rec~=rec or consumed.token~=token or consumed.complete==false then return false end
    return reopen(rec,token,cleanup_verified)
end

-- Recovery of a lost body consumes its certificate first. safe_destroy
-- detaches children before EntityKill, so checking only the root or only
-- the current frame would be unsafe. Track every ID before detachment.
local function remember(ids,e)
    if ids[e] then return end
    assert(alive(e),"invalid scratch entity")
    ids[e]=true
    for _,child in ipairs(EntityGetAllChildren(e) or {}) do remember(ids,child) end
end

-- Caller has scheduled destruction of the scratch player, BEFORE invoking
-- SetPlayerEntity. An unknown native result must never reopen this proof.
function M.defer_rollback(rec,token,player,frame)
    local a=consumed
    if rollback_wait or not a or a.rec~=rec or a.token~=token or a.player~=player
        or not a.complete or not frame or a.frame~=frame then return false end
    consumed=nil
    rollback_wait=a
    return true
end
function M.rollback_pending()
    return rollback_wait~=nil
end
function M.verify_rollback(frame,scope,dead,current)
    local a=rollback_wait
    if not a or frame==a.frame then return false end
    rollback_wait=nil
    if frame~=a.frame+1 or not dead or alive(current) or scope~=a.rec.scope
        or GlobalsGetValue(prefix.."commit","")~="" or GlobalsGetValue(prefix.."requires_commit","")~="1"
        or tostring(a.rec.nonce)~=GlobalsGetValue(prefix.."nonce","") then return false end
    for id in pairs(a.ids) do if alive(id) then return false end end
    -- Validate the saved rows and body without publishing a commit for even
    -- one frame. A new death, changed archive or bad row invalidates the retry.
    if not read_commit(scope,GlobalsGetValue("ew_local_player_dead",""),a.token) then return false end
    return reopen(a.rec,a.token,true)
end

function M.restore_inventory(player,rec,death_wands)
    local clones={}
    local attempt=consumed and consumed.rec==rec and consumed
    local native_call_inflight=false
    local reason="invalid"
    local function check(valid,code)
        if not valid then reason=code;error(code,0) end
    end
    local ok,active=pcall(function()
        if attempt then
            native_call_inflight=true
            assert(not attempt.ids,"spent restore attempt")
            attempt.ids,attempt.player={},player
            remember(attempt.ids,player)
            native_call_inflight=false
        end
        local inv=inventory(player)
        assert(inv.q and inv.f,"restore body inventory invalid")
        local x,y=EntityGetTransform(player)
        local selected
        for _,r in ipairs(rec.items) do
            native_call_inflight=true
            local e=util.deserialize_entity(r.data,x,y)
            assert(alive(e),"invalid item clone")
            clones[#clones+1]=e
            if attempt then remember(attempt.ids,e) end
            native_call_inflight=false
            check(not foreign(e),"foreign")
            check(item_signature(e,death_wands)==r.signature,"mismatch")
            r.clone=e
        end
        -- Reject release/foreign-source or another live canonical object.
        -- The scratch player's own copies and detached just-created clones
        -- are excluded; nothing outside that set is deleted or taken over.
        local clone_set,identities={},{}
        local function collect(e)
            if not alive(e) then return end
            clone_set[e]=true
            local c=EntityGetFirstComponentIncludingDisabled(e,"VariableStorageComponent","ew_foxy_stock_identity_v3")
            local id=value(c,"value_string")
            if type(id)=="string" and id~="" then
                local owner,key=id:match("^([^|]+)|(.+)$")
                check(owner and key and (not ctx or owner==ctx.my_id),"foreign")
                check(not identities[id],"duplicate")
                check(not GameHasFlagRun("ew_foxy_item_released_v3_"..key),"released")
                identities[id]=true
            end
            for _,child in ipairs(EntityGetAllChildren(e) or {}) do collect(child) end
        end
        for _,e in ipairs(clones) do collect(e) end
        if next(identities) then
            for _,e in ipairs(EntityGetWithTag("ew_foxy_stock_identity_v3") or {}) do
                if alive(e) and not clone_set[e] and EntityGetRootEntity(e)~=player then
                    local c=EntityGetFirstComponentIncludingDisabled(e,"VariableStorageComponent","ew_foxy_stock_identity_v3")
                    -- A remote representation can be stale OR genuinely held
                    -- by somebody else. Either is ambiguous: refuse and let
                    -- the host retry after it disappears rather than clone.
                    check(not identities[value(c,"value_string")],"duplicate")
                end
            end
        end
        local function strip(parent)
            for _,e in ipairs(EntityGetAllChildren(parent) or {}) do
                if alive(e) then
                    if comp(e,"ItemComponent") or foreign(e) then death_wands.safe_destroy(e)
                    elseif e==inv.q or e==inv.f then
                        for _,child in ipairs(EntityGetAllChildren(e) or {}) do death_wands.safe_destroy(child) end
                    else strip(e) end
                end
            end
        end
        strip(player)
        for _,e in ipairs(GameGetAllInventoryItems(player) or {}) do
            if alive(e) and EntityGetRootEntity(e)==player then death_wands.safe_destroy(e) end
        end
        for _,r in ipairs(rec.items) do
            local e=r.clone
            if EntityGetParent(e)~=0 then EntityRemoveFromParent(e) end
            EntityAddChild(inv[r.g],e)
            assert(EntityGetRootEntity(e)==player,"cannot reattach escrow item")
            local ic=comp(e,"ItemComponent")
            ComponentSetValue2(ic,"inventory_slot",r.x,r.y)
            ComponentSetValue2(ic,"has_been_picked_by_player",true)
            EntitySetComponentsWithTagEnabled(e,"enabled_in_world",false)
            EntitySetComponentsWithTagEnabled(e,"enabled_in_hand",false)
            EntitySetComponentsWithTagEnabled(e,"enabled_in_inventory",true)
            local a=comp(e,"AbilityComponent")
            if a then
                ComponentSetValue2(a,"mNextFrameUsable",0)
                ComponentSetValue2(a,"mCastDelayStartFrame",0)
                ComponentSetValue2(a,"mReloadNextFrameUsable",0)
            end
            death_wands.clean_sync(e)
            if r.active then selected=e end
        end
        return selected
    end)
    if attempt then attempt.complete=not native_call_inflight end
    if not ok then
        local cleaned=not native_call_inflight
        for _,e in ipairs(clones) do
            if alive(e) then death_wands.safe_destroy(e) end
            if alive(e) then cleaned=false end
        end
        print("EW death escrow restore failed: "..reason)
        return false,nil,cleaned,reason
    end
    return true,active
end
function M.rebind(player)
    local stock=dofile_once("mods/quant.ew/files/system/shop_slots/stock.lua")
    if not stock or not stock.rebind_archived then return end
    local function walk(e)
        if not alive(e) then return end
        pcall(stock.rebind_archived,e,player)
        for _,child in ipairs(EntityGetAllChildren(e) or {}) do walk(child) end
    end
    for _,e in ipairs(EntityGetAllChildren(player) or {}) do walk(e) end
end
return M
