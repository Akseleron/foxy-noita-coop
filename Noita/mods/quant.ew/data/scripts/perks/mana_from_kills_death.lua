-- Foxy Noita Co-op. Attribute mana to the marked shooter, never to the
-- spectator or the player currently controlled by this process.
local function credited_actor(victim)
    local actor
    for _,field in ipairs(EntityGetComponent(victim,"VariableStorageComponent") or {}) do
        if ComponentGetValue2(field,"name")=="mana_from_kills" then
            actor=ComponentGetValue2(field,"value_int")
        end
    end
    return actor
end

local function live(handle)
    return type(handle)=="number" and handle>0 and EntityGetIsAlive(handle)
end

function death()
    local victim=GetUpdatedEntityID()
    local x,y=EntityGetTransform(victim)
    if type(x)~="number" or type(y)~="number" then return end
    SetRandomSeed(GameGetFrameNum(),x+y+victim)
    local n=tonumber(GlobalsGetValue("PERK_PICKED_MANA_FROM_KILLS_PICKUP_COUNT","0")) or 0
    if n<1 then return end
    local actor=credited_actor(victim)
    for _=1,n do
        if not live(actor) then break end
        local effect=EntityLoad("data/entities/misc/perks/mana_from_kills_effect.xml",x,y)
        if live(effect) then
            -- Loading an effect can itself run Lua and invalidate the target.
            if live(actor) then EntityAddChild(actor,effect) else EntityKill(effect) end
        end
    end
end
