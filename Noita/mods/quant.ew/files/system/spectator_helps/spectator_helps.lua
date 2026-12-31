local rpc = net.new_rpc_namespace()
local module = {}
local shields, saved_energy = {}, {}

local function live(e)
    return e and e ~= 0 and EntityGetIsAlive(e)
end

local function source(p)
    if not p or p.dc or not live(p.entity) or EntityHasTag(p.entity, "heart_statue") then return false end
    return EntityHasTag(p.entity, ctx.proxy_opt.no_notplayer and "ew_foxy_timeout_ghost" or "ew_notplayer")
end

local function allowed(owner, target)
    local p, t = ctx.players[owner], ctx.players[target]
    return owner ~= target and source(p) and t and not t.dc and t.status and t.status.is_alive
        and live(t.entity) and t.entity ~= p.entity and not EntityHasTag(t.entity, "ew_notplayer")
        and not EntityHasTag(t.entity, "heart_statue") and not EntityHasTag(t.entity, "polymorphed")
end

local function remove(owner)
    local s = shields[owner]
    if not s then return end
    if live(s.ent) then
        if s.energy then
            saved_energy[owner] = ComponentGetValue2(s.energy, "energy")
            -- EntityKill can defer destruction until the end of the frame.
            EntitySetComponentIsEnabled(s.ent, s.energy, false)
        end
        EntityKill(s.ent)
    end
    shields[owner] = nil
end

local function attached(s, body)
    return s.parent == body and live(s.ent) and (not EntityGetParent or EntityGetParent(s.ent) == body)
end

-- One energy budget per spectator, independent of the selected avatar.
-- Rebinding a reconstructed body is local and must never echo another RPC.
local function bind(owner, target, rgbc)
    local body, old = ctx.players[target].entity, shields[owner]
    if old and old.target == target and attached(old, body) then return end
    remove(owner)
    local ent = EntityLoad("mods/quant.ew/files/system/spectator_helps/shield_base.xml")
    if not live(ent) then return end
    for _, part in ipairs(EntityGetComponentIncludingDisabled(ent, "ParticleEmitterComponent") or {}) do
        ComponentSetValue2(part, "color", rgbc)
    end
    local energy = (EntityGetComponentIncludingDisabled(ent, "EnergyShieldComponent") or {})[1]
    if energy and saved_energy[owner] ~= nil then
        ComponentSetValue2(energy, "energy", saved_energy[owner])
    end
    EntityAddChild(body, ent)
    shields[owner] = { target=target, ent=ent, parent=body, color=rgbc, energy=energy }
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.add_shield(target, rgbc)
    local owner = ctx.rpc_peer_id
    if ctx.proxy_opt.perma_death or GameHasFlagRun("ending_game_completed") or not allowed(owner, target) then
        remove(owner)
        return
    end
    bind(owner, target, rgbc)
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.del_shield()
    remove(ctx.rpc_peer_id)
end

local function aim(owner, s)
    local x, y = EntityGetTransform(s.parent)
    if not x or not y then return end
    local mx, my
    if owner ~= ctx.my_id then
        local p = ctx.players[owner]
        mx, my = p.mouse_x, p.mouse_y
    elseif GameGetIsGamepadConnected() then
        local dx, dy = InputGetJoystickAnalogStick(0, 1)
        if dx and dy then mx, my = x + 60*dx, y + 60*dy end
    else
        mx, my = DEBUG_GetMouseWorld()
    end
    if not mx or not my then return end
    local dx, dy = mx-x, my-y
    if dx*dx + dy*dy <= 350*350 then
        local sx, sy = EntityGetTransform(s.ent)
        if sx and sy then EntitySetTransform(s.ent, sx, sy, math.atan2(dy, dx)) end
    end
end

local last_target, last_sent, advertised
local function withdraw()
    -- Reliable add is sent before its local echo. A failed local EntityLoad
    -- does not imply that peers failed to attach their shield.
    if advertised or shields[ctx.my_id] then
        rpc.del_shield()
        advertised = nil
    end
end

local function sync_selection()
    local frame, target = GameGetFrameNum(), ctx.spectating_over_peer_id
    last_target = target
    local current = shields[ctx.my_id]
    if ctx.proxy_opt.perma_death or GameHasFlagRun("ending_game_completed")
        or not GameHasFlagRun("ew_flag_notplayer_active") or not allowed(ctx.my_id, target)
        or ModSettingGet("quant.ew.disable_shield") == true or ModSettingGet("quant.ew.disable_shields") == true then
        withdraw()
    elseif not current or current.target ~= target or not last_sent or frame - last_sent >= 300 then
        -- add_shield replaces the previous binding in one reliable message.
        last_sent, advertised = frame, target
        rpc.add_shield(target, ctx.proxy_opt.mina_color + 200 * 2 ^ 24)
    end
end

function module.on_spectate_target()
    sync_selection()
    local s = shields[ctx.my_id]
    if s then aim(ctx.my_id, s) end
end

-- A full entity snapshot can include someone else's shield child.
-- Keep only children registered on this client by the source's RPC.
local function clean(body)
    if not live(body) then return end
    for _, child in ipairs(EntityGetAllChildren(body) or {}) do
        if live(child) and EntityGetName(child) == "spectator_shield" then
            local tracked = false
            for _, s in pairs(shields) do
                if s.ent == child then tracked = true; break end
            end
            if not tracked then EntityKill(child) end
        end
    end
end

function module.on_local_player_spawn()
    clean(ctx.my_player.entity)
    last_sent = nil
end
module.on_local_player_polymorphed = module.on_local_player_spawn

function module.on_client_spawned(_, p)
    if p then clean(p.entity) end
    last_sent = nil
end
function module.on_client_polymorphed(_, p)
    if p then
        clean(p.entity)
        if p == ctx.players[ctx.spectating_over_peer_id] then last_sent = nil end
    end
end

function module.on_world_update()
    if GameHasFlagRun("ending_game_completed") or ctx.proxy_opt.perma_death then
        for owner in pairs(shields) do remove(owner) end
        last_target, last_sent, advertised = nil, nil, nil
        return
    end
    if last_target ~= ctx.spectating_over_peer_id or GameGetFrameNum() % 10 == 8 then sync_selection() end
    for owner, s in pairs(shields) do
        if not allowed(owner, s.target) then
            if owner == ctx.my_id then withdraw() else remove(owner) end
        else
            if not attached(s, ctx.players[s.target].entity) then
                bind(owner, s.target, s.color)
                s = shields[owner]
            end
            if s then
                -- A parent can disappear together with its children before
                -- the next update. Retain the last observable value, even 0.
                if s.energy then saved_energy[owner] = ComponentGetValue2(s.energy, "energy") end
                aim(owner, s)
            end
        end
    end
    for owner in pairs(saved_energy) do
        local p = ctx.players[owner]
        if p and not p.dc and p.status and p.status.is_alive and live(p.entity)
            and not EntityHasTag(p.entity, "ew_notplayer") and not EntityHasTag(p.entity, "heart_statue")
            and not EntityHasTag(p.entity, "ew_foxy_timeout_ghost") then
            saved_energy[owner] = nil
        end
    end
end

return module
