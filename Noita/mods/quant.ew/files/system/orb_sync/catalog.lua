-- The native orb count controls world progression. Keep the original
-- location for the shared revival point, independent of local loot delivery.
local M={}
local root="data/entities/items/orbs/"
M.prepared={}
M.virtual="mods/quant.ew/files/system/orb_sync/local/"
M.private_tag="ew_foxy_personal_orb"
M.id_tag="ew_foxy_personal_orb_id"
function M.generation()
    return tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) or 0
end
local function epoch()
    return tostring(M.generation()).."_"
end
function M.valid_id(n)
    return type(n)=="number" and n>=0 and n<=65535 and n%1==0
end
local function index(n)
    return type(n)=="number" and n%1==0 and n>=0 and (n<=11 or n==13)
end
function M.path(n)
    if index(n) then return root..("orb_%02d.xml"):format(n) end
end
function M.copy_path(n)
    if index(n) then return M.virtual..("orb_%02d.xml"):format(n) end
end
function M.copy_id(e)
    local v=EntityGetFirstComponentIncludingDisabled(e,"VariableStorageComponent",M.id_tag)
    if not v then return end
    local scope=ComponentGetValue2(v,"value_string")
    -- Pre-update saves do not have a generation stamp on their copies.
    if scope and scope~="" and scope~=epoch() then return end
    local id=ComponentGetValue2(v,"value_int")
    if M.valid_id(id) then return id end
end
function M.stamp(e,id)
    EntityAddComponent2(e,"VariableStorageComponent",{
        _tags=M.id_tag,name=M.id_tag,value_int=id,value_string=epoch(),
    })
end
function M.valid(id,x,y,asset)
    return M.valid_id(id) and index(asset) and (not index(id) or id==asset)
        and type(x)=="number" and type(y)=="number" and math.abs(x)<1000000 and math.abs(y)<1000000
end
function M.lookup(id)
    if not M.valid_id(id) then return end
    local entry=GlobalsGetValue("ew_foxy_orb_v5_"..epoch()..id,"")
    local a,b,c=entry:match("^([%d%.%-]+),([%d%.%-]+),(%d+)$")
    a,b,c=tonumber(a),tonumber(b),tonumber(c)
    if M.valid(id,a,b,c) then return {id,a,b,c} end
end
function M.remember(id,x,y,asset)
    if not M.valid(id,x,y,asset) or M.lookup(id) then return false end
    GlobalsSetValue("ew_foxy_orb_v5_"..epoch()..id,("%.3f,%.3f,%d"):format(x,y,asset))
    return true
end
function M.taken(id)
    return M.valid_id(id) and GameHasFlagRun("ew_foxy_orb_taken_v5_"..epoch()..id)
end
function M.claim(id)
    if not M.valid_id(id) or M.taken(id) then return false end
    GameAddFlagRun("ew_foxy_orb_taken_v5_"..epoch()..id)
    return true
end
local function history_key(id)
    return "ew_foxy_orb_discovered_before_v5_"..epoch()..id
end

-- Even a counter-only pickup records orbs_new/N in the local profile.
-- Only a previously unseen ordinary orb with a known local XML can create
-- this receipt. Never infer eligibility from a missing vanilla flag alone.
local has_local=ew_foxy_has_local_progress or HasFlagPersistent
local function pending_key(id)
    return ("ew_foxy_personal_orb_pending_v5_%02d"):format(id)
end
local function unlocked(id)
    return has_local(("progress_orb_pickup_%02d"):format(id))
end
function M.pending_discovery(id,asset)
    return id==asset and index(id) and has_local(pending_key(id))
        and not unlocked(id) and not GameIsDailyRunOrDailyPracticeRun()
end
function M.settle_discovery(id)
    -- Let the original script prove it actually unlocked this card. If
    -- the game or script stops first, the entitlement remains pending.
    if index(id) and has_local(pending_key(id)) and unlocked(id) then
        RemoveFlagPersistent(pending_key(id))
    end
end

-- The native counter pickup updates discovery immediately. Preserve the
-- actual local value from before that change until the real player picks.
function M.capture(id)
    local loc=M.lookup(id)
    local asset=loc and loc[4] or id
    if not index(asset) or M.taken(id) or GlobalsGetValue(history_key(id),"")~="" then return end
    local known=GameGetOrbCollectedAllTime(asset)
    if id==asset and M.prepared[id] and not GameIsDailyRunOrDailyPracticeRun() then
        if known==false and not unlocked(id) then
            AddFlagPersistent(pending_key(id))
        elseif M.pending_discovery(id,asset) then
            known=false
        end
    end
    if type(known)=="boolean" then GlobalsSetValue(history_key(id),known and "1" or "0") end
end
function M.previously_known(id)
    local flag=GlobalsGetValue(history_key(id),"")
    if flag~="" then return flag=="1" end
end

function M.describe(item)
    if EntityHasTag(item,M.private_tag) then
        local id=M.copy_id(item)
        local loc=id and M.lookup(id)
        if loc then return unpack(loc) end
        return
    end
    local c=EntityGetFirstComponentIncludingDisabled(item,"OrbComponent")
    if not c then return end
    local id=ComponentGetValue2(c,"orb_id")
    if not M.valid_id(id) then return end
    local file=EntityGetFilename(item) or ""
    local asset=tonumber(file:match("^data/entities/items/orbs/orb_(%d%d)%.xml$"))
    if file=="" and index(id) then asset=id end
    if not index(asset) then return end
    local x,y=EntityGetTransform(item)
    if M.valid(id,x,y,asset) then return id,x,y,asset end
end
return M
