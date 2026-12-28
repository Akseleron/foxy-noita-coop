-- Best-effort, explicit host rescue if the engine destroyed the local player
-- before the ordinary death transaction could archive it. Never replay a
-- historic death snapshot or restore inventory that may already have dropped.
local M={interval=120,max_age=240,interval_seconds=2,max_age_seconds=6}
local function alive(e) return type(e)=="number" and e~=0 and EntityGetIsAlive(e) end
local function component(e,kind)
    if not alive(e) then return nil end
    local c=EntityGetFirstComponentIncludingDisabled(e,kind)
    if c and c~=0 then return c end
end
local function valid_number(v) return type(v)=="number" and v==v and math.abs(v)<1000000 end
local function normal(e)
    return alive(e) and EntityGetName(e)=="DEBUG_NAME:player" and not EntityHasTag(e,"ew_notplayer")
        and not EntityHasTag(e,"heart_statue") and component(e,"ControlsComponent") and component(e,"DamageModelComponent")
end
local function has_foreign_heart(root)
    for _,child in ipairs(EntityGetAllChildren(root) or {}) do
        if alive(child) then
            if EntityHasTag(child,"heart_statue") or EntityHasTag(child,"ew_peer") or EntityHasTag(child,"ew_client") then return true end
            if has_foreign_heart(child) then return true end
        end
    end
    return false
end
local function wall()
    if not GameGetRealWorldTimeSinceStarted then return nil end
    local ok,t=pcall(GameGetRealWorldTimeSinceStarted)
    if ok and type(t)=="number" and t==t and t>=0 then return t end
end
function M.new()
    local state={generation=0,next=0}
    function state:sample(e,frame,seed)
        local now=wall()
        local changed=e~=self.entity or seed~=self.seed
        -- Avoid inspecting components between snapshots. A replacement body
        -- or world still needs immediate validation, even within the interval.
        if not changed and frame<self.next and (not now or not self.next_wall or now<self.next_wall) then return end
        if not normal(e) then return end
        if changed then
            self.entity,self.seed=e,seed
            self.generation=self.generation+1
            self.record=nil
        end
        self.next=frame+M.interval
        self.next_wall=now and now+M.interval_seconds
        if has_foreign_heart(e) then return end
        for _,item in ipairs(GameGetAllInventoryItems(e) or {}) do
            if alive(item) and (EntityHasTag(item,"heart_statue") or EntityHasTag(item,"ew_peer") or EntityHasTag(item,"ew_client")) then return end
        end
        local x,y=EntityGetTransform(e)
        if not valid_number(x) or not valid_number(y) then return end
        local ok,bytes=pcall(util.serialize_entity,e)
        if ok and type(bytes)=="string" and #bytes>0 then
            self.record={entity=e,seed=seed,generation=self.generation,frame=frame,wall=now,x=x,y=y,data=bytes}
        end
    end
    function state:take(e,frame,seed)
        local r=self.record
        self.record=nil
        local now=wall()
        if not r or r.entity~=e or r.seed~=seed or r.generation~=self.generation
            or frame<r.frame or frame-r.frame>M.max_age or alive(e)
            or (now and r.wall and (now<r.wall or now-r.wall>M.max_age_seconds)) then return nil end
        return r
    end
    function state:invalidate()
        self.entity=nil;self.record=nil;self.next=0;self.next_wall=nil
    end
    return state
end
function M.restore(record,death_wands,death_wallet)
    if type(record)~="table" or type(record.data)~="string" or not valid_number(record.x)
        or not valid_number(record.y) then return nil end
    local ok,ent=pcall(util.deserialize_entity,record.data,record.x,record.y)
    if not ok or not normal(ent) then
        if ok and alive(ent) then death_wands.safe_destroy(ent) end
        return nil
    end
    -- Remove every possibly duplicated item, including active items reparented
    -- outside an inventory container. Preserve the body and its actual perks.
    local function strip(parent)
        for _,child in ipairs(EntityGetAllChildren(parent) or {}) do
            if alive(child) then
                if EntityHasTag(child,"heart_statue") or EntityHasTag(child,"ew_peer") or EntityHasTag(child,"ew_client")
                    or component(child,"ItemComponent") then death_wands.safe_destroy(child)
                elseif EntityGetName(child)=="inventory_quick" or EntityGetName(child)=="inventory_full" then
                    for _,item in ipairs(EntityGetAllChildren(child) or {}) do death_wands.safe_destroy(item) end
                else strip(child) end
            end
        end
    end
    local stripped,why=pcall(function()
        strip(ent)
        for _,e in ipairs(GameGetAllInventoryItems(ent) or {}) do
            if alive(e) and EntityGetRootEntity(e)==ent then death_wands.safe_destroy(e) end
        end
        local inv=component(ent,"Inventory2Component")
        if inv then
            ComponentSetValue2(inv,"mActiveItem",0)
            ComponentSetValue2(inv,"mActualActiveItem",0)
            ComponentSetValue2(inv,"mForceRefresh",true)
        end
        assert(death_wallet.set(ent,0),"wallet clear failed")
    end)
    if not stripped then death_wands.safe_destroy(ent);return nil end
    local switched,result=pcall(np.SetPlayerEntity,ent)
    if not switched or result==false then death_wands.safe_destroy(ent);return nil end
    return ent
end
return M
