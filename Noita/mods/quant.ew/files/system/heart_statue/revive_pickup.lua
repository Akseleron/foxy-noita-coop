local map_scope = dofile_once("mods/quant.ew/files/core/map_scope.lua")
local enqueue = dofile("mods/quant.ew/files/system/heart_statue/revive_queue.lua")
return function(item, picker, kind)
    local personal=kind<=5 and GameHasFlagRun("ew_foxy_personal_hearts_active")
    if kind<=5 and not personal then return true end
    if not picker or picker == 0 or not EntityHasTag(picker,"player_unit")
        or EntityHasTag(picker,"ew_client") then return false end
    local orb_reward=EntityHasTag(item,"ew_foxy_orb_no_charge")
    local x,y = EntityGetTransform(item)
    local com=EntityGetFirstComponentIncludingDisabled(item,"VariableStorageComponent","ew_foxy_personal_heart_slot")
    if com and com~=0 then
        local id,sx,sy=ComponentGetValue2(com,"value_string"):match("^(%d+)_(%-?%d+)_(%-?%d+)$")
        if id and (tonumber(id)==kind or (orb_reward and (id=="8" or id=="9"))) then
            x,y,kind=tonumber(sx),tonumber(sy),tonumber(id)
        end
    end
    -- Orb rewards use their own id. Never consume a normal heart next to an
    -- orb, even when both use heart.xml and exactly the same coordinates.
    if orb_reward and kind~=8 and kind~=9 then
        local orb=EntityGetFirstComponentIncludingDisabled(item,"VariableStorageComponent","ew_foxy_personal_orb_heart")
        if not orb or orb==0 then return true end -- legacy, unstamped reward
        local key=ComponentGetValue2(orb,"value_string")
        local generation,id=key:match("^(%d+)_(%d+)$")
        local receipt="ew_foxy_personal_orb_heart_taken_"..key
        if not generation or tonumber(generation)~=map_scope.current() or tonumber(id)>65535 or GameHasFlagRun(receipt) then
            if EntityGetIsAlive(item) then EntityKill(item) end
            return false
        end
        GameAddFlagRun(receipt)
        return true
    end
    if (kind>=1 and kind<=5 or kind==8 or kind==9) and x and y then
        local sx,sy=math.floor(x+0.5),math.floor(y+0.5)
        local scope=map_scope.tag()
        local receipt="ew_foxy_heart_personal_taken_"..scope..kind.."_"..sx.."_"..sy
        local stock=dofile_once("mods/quant.ew/files/system/heart_statue/heart_stock.lua")
        -- Native callbacks can run twice before the deferred EntityKill.
        -- Suppress the actual HP award as well as the second revival point.
        if GameHasFlagRun(receipt) or stock.picked_near(sx,sy,kind,scope) then
            if EntityGetIsAlive(item) then EntityKill(item) end
            return false
        end
        GameAddFlagRun(receipt)
        if kind<=5 then
            local key="ew_foxy_hp_taken_near_"..scope..math.floor(sx/32).."_"..math.floor(sy/32)
            local old=GlobalsGetValue(key,"")
            if #old<900 then GlobalsSetValue(key,old..sx..","..sy..","..kind..";") end
        end
    end
    if not orb_reward then enqueue(x,y,kind) end
    return true
end
