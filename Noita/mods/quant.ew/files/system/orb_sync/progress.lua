-- Shared world progress is a native counter. Its synthetic pickup must
-- never execute the vanilla reward script (it lacks the original XML data).
local catalog=dofile_once("mods/quant.ew/files/system/orb_sync/catalog.lua")
local M={}
local pending,proxies={},{}
local count=0
local limit=512

function M.reset()
    for _,p in pairs(proxies) do
        if EntityGetIsAlive(p.id) then EntityKill(p.id) end
    end
    pending,proxies,count={},{},0
end

function M.found()
    local state=EntityGetFirstComponent(GameGetWorldStateEntity(),"WorldStateComponent")
    return state and ComponentGetValue2(state,"orbs_found_thisrun") or {}
end

function M.request(ids,known)
    if type(ids)~="table" or #ids>limit then return end
    local unique={}
    for i=1,#ids do
        local id=ids[i]
        if catalog.valid_id(id) then
            if count<limit and not known[id] and not pending[id] then
                pending[id]=true
                count=count+1
            end
            if pending[id] or known[id] then unique[id]=true end
        end
    end
    return unique
end

function M.waiting(id) return pending[id] end
function M.active() return count>0 end

local function create(player,id)
    if GameHasFlagRun("ew_foxy_personal_hp_active") then catalog.capture(id) end
    local e=EntityCreateNew()
    EntityAddTag(e,"ew_no_enemy_sync")
    EntityAddTag(e,"ew_foxy_orb_reward_proxy")
    EntityAddComponent2(e,"ItemComponent",{enable_orb_hacks=true,auto_pickup=true})
    EntityAddComponent2(e,"OrbComponent",{orb_id=id})
    EntitySetTransform(e,EntityGetTransform(player))
    return e
end

function M.tick(known,player,frame)
    local budget=4
    for id in pairs(pending) do
        local p=proxies[id]
        if known[id] then
            if p and EntityGetIsAlive(p.id) then EntityKill(p.id) end
            pending[id],proxies[id]=nil,nil
            count=count-1
        elseif player and budget>0 then
            if not p or (not EntityGetIsAlive(p.id) and frame>=p.next_try) then
                proxies[id]={id=create(player,id),next_try=frame+90}
                budget=budget-1
            elseif frame%15==0 and EntityGetIsAlive(p.id) then
                EntitySetTransform(p.id,EntityGetTransform(player))
            end
        end
    end
end
return M
