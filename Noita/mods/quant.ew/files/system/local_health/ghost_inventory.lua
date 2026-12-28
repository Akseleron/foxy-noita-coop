-- Ordinary ghosts carry the actual local inventory. Never clone these items:
-- EntityKill can leave the old canonical stock item alive until end of frame.
-- Timed ghosts use separate non-loot copies and never enter this path.
local M={}
local tag="ew_foxy_live_inventory_v1"
local function alive(e) return e and e~=0 and EntityGetIsAlive(e) end
local function component(e,kind)
    local c=EntityGetFirstComponentIncludingDisabled(e,kind)
    if c and c~=0 then return c end
end
local function inventory(e)
    assert(alive(e) and not EntityHasTag(e,"ew_client"),"invalid local body")
    local inv={c=assert(component(e,"Inventory2Component"),"missing Inventory2")}
    for _,child in ipairs(EntityGetAllChildren(e) or {}) do
        if alive(child) then
            local name=EntityGetName(child)
            if name=="inventory_quick" or name=="inventory_full" then
                assert(not inv[name],"ambiguous inventory")
                inv[name]=child
            end
        end
    end
    assert(inv.inventory_quick and inv.inventory_full,"missing inventory containers")
    return inv
end
local function move(r,parent,owner)
    local e=r.e
    if EntityGetParent(e)~=parent then
        if (EntityGetParent(e) or 0)~=0 then EntityRemoveFromParent(e) end
        EntityAddChild(parent,e)
    end
    assert(EntityGetParent(e)==parent and EntityGetRootEntity(e)==owner,"inventory attachment failed")
    ComponentSetValue2(r.ic,"inventory_slot",r.x,r.y)
    EntitySetComponentsWithTagEnabled(e,"enabled_in_world",false)
    EntitySetComponentsWithTagEnabled(e,"enabled_in_hand",false)
    EntitySetComponentsWithTagEnabled(e,"enabled_in_inventory",true)
end

local function prepare(tx,returning,backup)
    local from,to=tx.from,tx.to
    assert(from~=to and not EntityHasTag(from,"ew_foxy_timeout_ghost"),"not an ordinary form")
    local src,dst=inventory(from),inventory(to)
    tx.src,tx.dst=src.c,dst.c
    local primary=ComponentGetValue2(src.c,"mActiveItem")
    local actual=ComponentGetValue2(src.c,"mActualActiveItem")
    local seen={}
    local function collect(e,parent)
        if not alive(e) or seen[e] then return end
        assert(EntityGetRootEntity(e)==from and not EntityHasTag(e,"ew_foxy_ghost_wand")
            and not EntityHasTag(e,"ew_foxy_claim_pending") and not EntityHasTag(e,"polymorphed_player")
            and not EntityHasTag(e,"heart_statue") and not EntityHasTag(e,"ew_client"),"not owned inventory")
        local ic=assert(component(e,"ItemComponent"),"invalid inventory entry")
        local x,y=ComponentGetValue2(ic,"inventory_slot")
        assert(type(x)=="number" and type(y)=="number","missing inventory slot")
        tx.items[#tx.items+1]={e=e,ic=ic,old=EntityGetParent(e),new=parent,x=x,y=y}
        seen[e]=true
    end
    -- Old ordinary ghosts carried only the quick row. Their full bag still
    -- belongs to the serialized player and must survive a save migration.
    local legacy=returning and not EntityHasTag(from,tag)
    for _,name in ipairs({"inventory_quick","inventory_full"}) do
        local items=EntityGetAllChildren(src[name]) or {}
        local keep=legacy and name=="inventory_full" and #items==0
        if not keep then
            for _,e in ipairs(items) do collect(e,dst[name]) end
            for _,e in ipairs(EntityGetAllChildren(dst[name]) or {}) do
                if alive(e) then
                    -- Only old quick archives could include a deferred-kill
                    -- duplicate. Never overwrite an unexpected live inventory.
                    assert(legacy and name=="inventory_quick" and EntityGetRootEntity(e)==to,
                        "unexpected destination item")
                    backup.safe_destroy(e)
                end
            end
        end
    end
    -- Equip can temporarily put an owned wand directly under the player.
    -- Never follow a stale active ID to a thrown wand or another character.
    local function direct(e)
        if alive(e) and not seen[e] and EntityGetParent(e)==from and component(e,"ItemComponent") then
            collect(e,dst.inventory_quick)
        end
    end
    direct(primary)
    direct(actual)
    for _,e in ipairs(GameGetAllInventoryItems(from) or {}) do direct(e) end
    tx.active=seen[primary] and primary or seen[actual] and actual or nil
    if not returning then EntityAddTag(to,tag) end
    for _,field in ipairs({"full_inventory_slots_x","full_inventory_slots_y","quick_inventory_slots"}) do
        local n=ComponentGetValue2(src.c,field)
        if not returning and type(n)=="number"
            and n>(ComponentGetValue2(dst.c,field) or 0) then ComponentSetValue2(dst.c,field,n) end
    end
    for _,field in ipairs({"mActiveItem","mActualActiveItem","mThrowItem"}) do
        local target=ComponentGetValue2(dst.c,field)
        if type(target)=="number" and target~=0 then ComponentSetValue2(dst.c,field,0) end
        local old=ComponentGetValue2(src.c,field)
        if seen[old] then
            tx.fields[field]=old
            ComponentSetValue2(src.c,field,0)
        end
    end
    for i,r in ipairs(tx.items) do
        tx.moved=i
        move(r,r.new,to)
    end
end

-- Undo a failed archive or native switch before retiring the scratch body.
function M.abort(tx,backup)
    local clean=true
    for i=tx.moved,1,-1 do
        local r=tx.items[i]
        if alive(r.e) then
            local ok=pcall(move,r,r.old,tx.from)
            if not ok then
                clean=false
                print("EW ghost inventory: unable to return item, keeping both bodies")
            end
        end
    end
    if tx.src then
        for field,e in pairs(tx.fields) do ComponentSetValue2(tx.src,field,e) end
        ComponentSetValue2(tx.src,"mForceRefresh",true)
    end
    if clean and tx.to~=tx.from and alive(tx.to) and not EntityHasTag(tx.to,"ew_client") then
        backup.safe_destroy(tx.to)
    end
end

function M.begin(from,to,returning,backup)
    local tx={from=from,to=to,items={},fields={},moved=0}
    local ok,err=pcall(prepare,tx,returning,backup)
    if ok then return tx end
    print("EW ghost inventory: keeping current form: "..tostring(err))
    M.abort(tx,backup)
end

function M.finish(tx)
    if tx.active and alive(tx.active) and EntityGetRootEntity(tx.active)==tx.to then
        pcall(np.SetActiveHeldEntity,tx.to,tx.active,false,false)
    end
    ComponentSetValue2(tx.dst,"mForceRefresh",true)
    if ctx.events then ctx.events.inventory_maybe_just_changed=true end
    print("EW ghost inventory: transferred "..#tx.items.." owned items")
end
return M
