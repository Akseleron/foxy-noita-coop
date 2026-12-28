local rpc = net.new_rpc_namespace()

local shield_entities = {}

local function remove_shield(peer_id)
    if shield_entities[peer_id] ~= nil then
        if EntityGetIsAlive(shield_entities[peer_id][2]) then
            EntityKill(shield_entities[peer_id][2])
        end
        shield_entities[peer_id] = nil
    end
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.add_shield(target, rgbc)
    if GameHasFlagRun("ending_game_completed") or target == nil or ctx.players[target] == nil then
        return
    end
    local owner=ctx.players[ctx.rpc_peer_id]
    if ctx.proxy_opt.no_notplayer and (not owner or not owner.entity or owner.entity==0 or not EntityGetIsAlive(owner.entity)
        or not EntityHasTag(owner.entity,"ew_foxy_timeout_ghost")) then return end
    local entity = ctx.players[target].entity
    if not entity or entity==0 or not EntityGetIsAlive(entity) or EntityHasTag(entity, "polymorphed") then
        return
    end
    if shield_entities[ctx.rpc_peer_id] == nil or shield_entities[ctx.rpc_peer_id][1] ~= target then
        if shield_entities[ctx.rpc_peer_id] ~= nil and EntityGetIsAlive(shield_entities[ctx.rpc_peer_id][2]) then
            EntityKill(shield_entities[ctx.rpc_peer_id][2])
        end
        local ent = EntityLoad("mods/quant.ew/files/system/spectator_helps/shield_base.xml")
        if not ent or ent==0 or not EntityGetIsAlive(ent) then return end
        for _, part in ipairs(EntityGetComponentIncludingDisabled(ent, "ParticleEmitterComponent") or {}) do
            ComponentSetValue2(part, "color", rgbc)
        end
        EntityAddChild(entity, ent)
        shield_entities[ctx.rpc_peer_id] = { target, ent }
    end
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.del_shield()
    remove_shield(ctx.rpc_peer_id)
end

local module = {}

local function is_acceptable_help_target(spectating_over)
    -- No helping myself
    if spectating_over == ctx.my_id then
        return false
    end
    -- No helping notplayers
    local player_data = ctx.players[spectating_over]
    if player_data == nil or player_data.status == nil or not player_data.status.is_alive then
        return false
    end
    -- No helping polied players
    if EntityHasTag(player_data.entity, "polymorphed") then
        return false
    end
    if shield_entities[ctx.my_id] ~= nil then
        if shield_entities[ctx.my_id][1] ~= spectating_over then
            rpc.del_shield()
            return false
        end
        return GameGetFrameNum() % 300 < 10
    end
    return true
end

local function kill_all_shields()
    for _, child in ipairs(EntityGetAllChildren(ctx.my_player.entity) or {}) do
        if EntityGetName(child) == "spectator_shield" then
            EntityKill(child)
        end
    end
end

function module.on_local_player_spawn()
    -- Cleanup after restarts
    kill_all_shields()
end

function module.on_local_player_polymorphed(_currently_polymorphed)
    kill_all_shields()
end

local last_spectate

function module.on_world_update()
    if GameHasFlagRun("ending_game_completed") or ctx.proxy_opt.perma_death then
        for owner in pairs(shield_entities) do remove_shield(owner) end
        last_spectate=nil
        return
    end
    if ctx.proxy_opt.no_notplayer and not EntityHasTag(ctx.my_player.entity,"ew_foxy_timeout_ghost") then
        -- Clean only our own prior ghost shield, not other clients' shields.
        if shield_entities[ctx.my_id] ~= nil then rpc.del_shield() end
        last_spectate=nil
        -- Remote ghosts must still receive aim/visual updates in Alternate mode.
    elseif GameGetFrameNum() % 10 == 8 then
        local notplayer_active = GameHasFlagRun("ew_flag_notplayer_active")
        local disabled = ModSettingGet("quant.ew.disable_shield") == true
            or ModSettingGet("quant.ew.disable_shields") == true
        if shield_entities[ctx.my_id] ~= nil and not EntityGetIsAlive(shield_entities[ctx.my_id][2]) then
            rpc.del_shield()
        end
        if
            notplayer_active
            and ctx.spectating_over_peer_id ~= nil
            and is_acceptable_help_target(ctx.spectating_over_peer_id)
            and not disabled
        then
            local rgbc = ctx.proxy_opt.mina_color + 200 * 2 ^ 24
            rpc.add_shield(ctx.spectating_over_peer_id, rgbc)
        elseif shield_entities[ctx.my_id] ~= nil and (not notplayer_active or disabled
            or ctx.spectating_over_peer_id==nil or last_spectate~=ctx.spectating_over_peer_id) then
            rpc.del_shield()
        end
        last_spectate = ctx.spectating_over_peer_id
    end
    -- Update every ghost's shield independently, even if another shield is
    -- invalid or points outside the owner's cursor range. No nested-loop goto.
    for shield_id, shield in pairs(shield_entities) do
        local owner=ctx.players[shield_id]
        local target=ctx.players[shield[1]]
        if not owner or owner.dc or not target or target.dc
            or not shield[2] or shield[2]==0 or not EntityGetIsAlive(shield[2])
            or not target.entity or target.entity==0 or not EntityGetIsAlive(target.entity)
            or EntityHasTag(target.entity,"polymorphed")
            or (ctx.proxy_opt.no_notplayer and (not owner.entity or owner.entity==0
                or not EntityGetIsAlive(owner.entity) or not EntityHasTag(owner.entity,"ew_foxy_timeout_ghost"))) then
            remove_shield(shield_id)
        else
            local my_x,my_y=EntityGetTransform(target.entity)
            local his_x,his_y
            if shield_id==ctx.my_id then
                if GameGetIsGamepadConnected() then
                    local x,y=InputGetJoystickAnalogStick(0,1)
                    if x and y and my_x and my_y then his_x,his_y=x*60+my_x,y*60+my_y end
                else his_x,his_y=DEBUG_GetMouseWorld() end
            else his_x,his_y=owner.mouse_x,owner.mouse_y end
            if my_x and my_y and his_x and his_y then
                local dx,dy=his_x-my_x,his_y-my_y
                if dx*dx+dy*dy<=350*350 then
                    local x,y=EntityGetTransform(shield[2])
                    if x and y then EntitySetTransform(shield[2],x,y,math.atan2(dy,dx)) end
                end
            end
        end
    end
end

return module
