-- Only a verified DES owner announces a synchronous vanilla wand spawn.
-- Other rewards and boss mechanics still run through the original callback.
local M={}
local base="mods/quant.ew/files/system/"
local map=dofile_once("mods/quant.ew/files/core/map_scope.lua")
local backup=dofile_once(base.."heart_statue/death_wands.lua")
local stock=dofile_once(base.."shop_slots/stock.lua")
local spawn=dofile_once(base.."world_wands/spawn.lua")
local is_wand=dofile_once(base.."world_wands/assets.lua")
local function prefix() return "ew_foxy_boss_wand_v1_"..map.tag() end
local function valid_gid(gid)
    -- Keep the full decimal DES u64. tonumber loses identity above 2^53.
    return type(gid)=="string" and #gid<=20 and gid:match("^[1-9]%d*$")~=nil
        and (#gid<20 or gid<="18446744073709551615")
end
function M.valid(key)
    if type(key)~="string" or #key>100 then return false end
    local gid,slot=key:match("^"..prefix().."(%d+)_([1-9]%d?)$")
    return valid_gid(gid) and tonumber(slot)<=32
end
function M.install()
    -- This is the only death callback with an explicit association in DES.
    -- Do not infer reward semantics from an arbitrary boss XML filename.
    ModLuaFileAppend("data/scripts/animals/boss_dragon_death.lua",base.."world_wands/boss_death.lua")
end

local function source(e)
    if EntityHasTag(e,"ew_foxy_replayed_enemy_death") then return nil,false end
    if not EntityHasTag(e,"boss_dragon") then return end
    for _,c in ipairs(EntityGetComponentIncludingDisabled(e,"VariableStorageComponent") or {}) do
        if ComponentGetValue2(c,"name")=="ew_gid_lid" then
            local gid=ComponentGetValue2(c,"value_string")
            local owner=ComponentGetValue2(c,"value_bool")
            if valid_gid(gid) and type(owner)=="boolean" then return gid,owner end
            return
        end
    end
end
local function safe_position(x,y)
    return type(x)=="number" and type(y)=="number" and math.abs(x)<=1000000 and math.abs(y)<=1000000
end
local function mark(e,key)
    local origin="wand:"..key
    return spawn.mark(e,origin) and stock.key(e)==origin
end

-- Only catalogue replicas are disposable. A failed owner registration
-- must keep the real vanilla drop with its deck untouched.
function M.mark_replica(e,key)
    local ok,registered=pcall(mark,e,key)
    if ok and registered then return true end
    if EntityGetIsAlive(e) and EntityGetRootEntity(e)==e then
        EntityAddTag(e,"ew_no_enemy_sync")
        backup.safe_destroy(e)
    end
    return false
end

local function finish(r,owns,success)
    local e,key=r.entity,r.key
    if not EntityGetIsAlive(e) or EntityGetRootEntity(e)~=e then return end
    local duplicate=not owns or GameHasFlagRun(key) or stock.was_claimed("wand:"..key)
    -- Reserve the slot even for an unsupported or interrupted original.
    -- Such an object stays vanilla; never replace or reroll it on retry.
    if owns and not duplicate then GameAddFlagRun(key) end
    local ok,after=pcall(backup.signature,e)
    local x,y=EntityGetTransform(e)
    local simple=success and key and ok and after and after==r.signature
        and safe_position(x,y) and x==r.x and y==r.y
    if duplicate then
        -- Replicas may run the same callback. Give it a real temporary
        -- wand, so scripts adding actions never see an invalid dummy ID.
        EntityAddTag(e,"ew_no_enemy_sync")
        backup.safe_destroy(e)
        if simple and not owns then
            CrossCall("ew_foxy_boss_witness",key,r.file,x,y)
        end
        return
    end
    if not simple then return end
    GameAddFlagRun("ew_foxy_boss_stock_v1")
    if mark(e,key) then
        CrossCall("ew_foxy_world_wand_discovered",key,r.file,x,y)
    end
end

function M.run(original,...)
    local ready,enabled=pcall(CrossCall,"ew_foxy_boss_enabled")
    if not ready or not enabled then return original(...) end
    local gid,owns=source(GetUpdatedEntityID())
    if owns==nil then return original(...) end
    local load,camera=EntityLoad,EntityLoadCameraBound
    local slot,created=0,{}
    local function wrap(fn)
        return function(file,x,y,...)
            if not is_wand(file) or not safe_position(x,y) or slot>=32 then
                return fn(file,x,y,...)
            end
            slot=slot+1
            local key=gid and (prefix()..gid.."_"..slot)
            local e=load(file,x,y,...)
            if e and e~=0 and EntityGetIsAlive(e) then
                local ok,signature=pcall(backup.signature,e)
                created[#created+1]={entity=e,file=file,key=key,x=x,y=y,signature=ok and signature}
            end
            return e
        end
    end
    EntityLoad=wrap(load)
    if type(camera)=="function" then EntityLoadCameraBound=wrap(camera) end
    local ok,result=pcall(original,...)
    EntityLoad,EntityLoadCameraBound=load,camera
    for _,r in ipairs(created) do
        local done=pcall(finish,r,owns,ok)
        if not done then print("EW boss: reward registration failed") end
    end
    if not ok then error(result,0) end
    return result
end
return M
