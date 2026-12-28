-- Alternate-health support. Reuse the native weak spectator shield, independent of
-- the baseline ghost mode. Every carried statue owns one independent shield.
-- Keep shields indexed by the dead peer, not the carrier: two hearts yield two shields.
local M={}
local key="foxy.ew.carried_shield.aim.v1"
local name="foxy_carried_heart_shield"
local source_xml="mods/quant.ew/files/system/spectator_helps/shield_base.xml"
local shields,saved_energy,aim={},{},{}
local last_target,last_frame,last_disabled,last_reliable=nil,-1000,nil,-1000
local aim_ttl=360

local function alive(ent)
    return ent and ent~=0 and EntityGetIsAlive(ent)
end
local function valid_player(p)
    return p and not p.dc and alive(p.entity) and not EntityHasTag(p.entity,"polymorphed")
        and not EntityHasTag(p.entity,"ew_notplayer") and (not p.status or p.status.is_alive~=false)
end
local function carrier_of(player)
    if not player or player.dc or not alive(player.entity) or not EntityHasTag(player.entity,"heart_statue") then return end
    local root=EntityGetRootEntity(player.entity)
    if not alive(root) or root==player.entity then return end
    local carrier=player_fns.get_player_data_by_local_entity_id(root)
    if valid_player(carrier) and carrier.entity==root then return carrier end
end
local function valid_angle(a)
    return type(a)=="number" and a==a and math.abs(a)<=math.pi+0.001
end
local function local_angle(carrier)
    if GameGetIsGamepadConnected() then
        local x,y=InputGetJoystickAnalogStick(0,1)
        if x and y and x*x+y*y>0.04 then return math.atan2(y,x) end
        return
    end
    local x,y=EntityGetTransform(carrier.entity)
    local mx,my=DEBUG_GetMouseWorld()
    if x and y and mx and my then
        local dx,dy=mx-x,my-y
        if dx*dx+dy*dy>0.25 and dx*dx+dy*dy<=350^2 then return math.atan2(dy,dx) end
    end
end

net.net_handling.mod[key]=function(peer,msg)
    if not ctx.ready or ctx.run_ended or peer==ctx.my_id or type(msg)~="table"
        or type(msg[1])~="number" or msg[1]%1~=0 or msg[1]<0 or msg[1]>2^31
        or not ctx.players[peer] then return end
    local old=aim[peer]
    if old and msg[1]<=old.seq and GameGetFrameNum()-old.seen<480 then return end
    if msg[2]==false then
        aim[peer]={seq=msg[1],seen=GameGetFrameNum(),off=true}
    elseif type(msg[2])=="string" and ctx.players[msg[2]] and msg[2]~=peer and valid_angle(msg[3]) then
        aim[peer]={seq=msg[1],seen=GameGetFrameNum(),target=msg[2],angle=msg[3]}
    end
end

local function remove(owner)
    local s=shields[owner]
    if not s then return end
    if alive(s.ent) then
        local energy=EntityGetFirstComponentIncludingDisabled(s.ent,"EnergyShieldComponent")
        if energy then saved_energy[owner]=ComponentGetValue2(energy,"energy") end
        EntityKill(s.ent)
    end
    shields[owner]=nil
end

local function publish(now)
    local carrier=carrier_of(ctx.my_player)
    local off=carrier ~= nil and (ModSettingGet("quant.ew.disable_shield") == true
        or ModSettingGet("quant.ew.disable_shields") == true)
    local target=not off and carrier and carrier.peer_id or false
    local changed=target~=last_target or off~=last_disabled
    local heartbeat=now-last_reliable>=120 or now<last_reliable
    if target and (changed or heartbeat or now-last_frame>=6) then
        local old=aim[ctx.my_id]
        local angle=local_angle(carrier) or (old and old.target==target and old.angle) or 0
        aim[ctx.my_id]={target=target,angle=angle,seq=now,seen=now}
        local reliable=changed or heartbeat
        net.send(key,{now,target,angle},reliable)
        last_frame=now
        if reliable then last_reliable=now end
    elseif not target and (changed or (carrier and heartbeat)) then
        aim[ctx.my_id]={off=true,seq=now,seen=now}
        -- Repeat a disabled carried-heart state for late joiners. The
        -- receiver also requires fresh, matching aim before creating a shield.
        if carrier or last_target then
            net.send(key,{now,false},true)
            last_reliable=now
        end
    end
    last_target,last_disabled=target,off
end

function M.on_world_update()
    if not ctx.ready or ctx.run_ended or ctx.proxy_opt.pvp or GameHasFlagRun("ending_game_completed") then
        for holder in pairs(shields) do remove(holder) end
        return
    end
    local now=GameGetFrameNum()
    publish(now)
    local selected={}
    for owner,p in pairs(ctx.players) do
        if p.dc then aim[owner]=nil end
        local carrier=carrier_of(p)
        local direction=aim[owner]
        if carrier and direction and not direction.off and direction.target==carrier.peer_id
            and now-direction.seen>=0 and now-direction.seen<=aim_ttl then
            selected[owner]=carrier
        end
    end
    for owner,entry in pairs(shields) do
        local holder=selected[owner]
        if not holder or holder.peer_id~=entry.holder or holder.entity~=entry.parent or not alive(entry.ent) then
            remove(owner)
        end
    end
    for owner,carrier in pairs(selected) do
        local s=shields[owner]
        if not s then
            local x,y=EntityGetTransform(carrier.entity)
            local ent=EntityLoad(source_xml,x,y)
            if alive(ent) then
                EntitySetName(ent,name)
                EntityAddTag(ent,"ew_no_enemy_sync")
                EntityAddChild(carrier.entity,ent)
                local energy=EntityGetFirstComponentIncludingDisabled(ent,"EnergyShieldComponent")
                if energy and saved_energy[owner]~=nil then
                    ComponentSetValue2(energy,"energy",saved_energy[owner])
                end
                s={owner=owner,holder=carrier.peer_id,parent=carrier.entity,ent=ent,angle=0}
                shields[owner]=s
            end
        end
        if s then
            local a=aim[owner]
            if a and a.target==carrier.peer_id and valid_angle(a.angle) then
                local delta=math.atan2(math.sin(a.angle-s.angle),math.cos(a.angle-s.angle))
                s.angle=s.angle+delta*0.5
            end
            local x,y=EntityGetTransform(s.ent)
            if x and y then EntitySetTransform(s.ent,x,y,s.angle) end
        end
    end
    -- Successful resurrection starts a new life: a later death gets a fresh
    -- shield. Do not reset energy merely on throwing or switching carriers.
    for owner in pairs(saved_energy) do
        local p=ctx.players[owner]
        if p and not p.dc and p.status and p.status.is_alive==true and alive(p.entity)
            and not EntityHasTag(p.entity,"ew_notplayer") then
            saved_energy[owner]=nil
        end
    end
end

local function clean_serialized(ent)
    if not alive(ent) then return end
    for _,child in ipairs(EntityGetAllChildren(ent) or {}) do
        if EntityGetName(child)==name then
            local tracked
            for owner,s in pairs(shields) do
                if s.ent==child then tracked=owner;break end
            end
            if tracked then remove(tracked) else EntityKill(child) end
        end
    end
end
local function local_form_changed()
    clean_serialized(ctx.my_player.entity)
    aim[ctx.my_id]=nil
    last_target,last_frame,last_disabled,last_reliable=nil,-1000,nil,-1000
end
local function remote_form_changed(peer,p)
    -- New/replaced player entities can contain stale shield children from the
    -- complete entity snapshot. Rebuild only from the current carrier and aim.
    if p then clean_serialized(p.entity) end
    aim[peer]=nil
    remove(peer)
end
M.on_local_player_spawn=local_form_changed
M.on_local_player_polymorphed=local_form_changed
M.on_client_spawned=remote_form_changed
M.on_client_polymorphed=remote_form_changed

return M
