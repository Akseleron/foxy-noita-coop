-- Local-health only. A replica/status can veto an end, never authorize one.
-- The host asks the owners once after the normal 120-frame death window.
local M = {}
local probe, answer = "foxy.party.check.1", "foxy.party.answer.1"
local function scope()
    local seed, run = tonumber(StatsGetValue("world_seed")), tonumber(ctx.proxy_opt.world_num)
    if seed and seed > 0 and run and ctx.host_id and ctx.host_id ~= 0 then
        return ctx.host_id .. ":" .. seed .. ":" .. run .. ":" .. (tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) or 0)
    end
end

M.scope = scope

local function body(p)
    return p and not p.dc and p.entity and p.entity ~= 0 and EntityGetIsAlive(p.entity)
end

local function local_state()
    local p = ctx.my_player
    if not ctx.ready or ctx.run_ended or ctx.biome_pending or ctx.proxy_opt.foxy_recovering
        or ctx.recovery_guard_active or net.connect_failed or net.connection_lost
        or not body(p) or ctx.players[ctx.my_id] ~= p or GameHasFlagRun("ew_kill_player") then return end
    local dead = GameHasFlagRun("ew_flag_notplayer_active")
    local form = EntityHasTag(p.entity,"ew_notplayer") or EntityHasTag(p.entity,"heart_statue")
    if dead == form then return dead and "dead" or "alive" end
end

local run, witnessed, required, newcomers, countdown, pending, permit, finished
local missing, logged, serial = {}, {}, 0

local function defer(reason)
    if not logged[reason] then
        print("Foxy EW: automatic game over deferred (" .. reason .. ")")
        logged[reason] = true
    end
    return false
end

local function ticket(token)
    return {token=token, revision=ctx.foxy_party_revision, frame=GameGetFrameNum(), entity=ctx.my_player.entity}
end

function M.cancel()
    countdown, pending, permit = nil, nil, nil
end

function M.observe()
    local state = local_state()
    if state ~= "dead" then M.cancel() end
    -- The initial seed can be unavailable at spawn. Bind once after it
    -- arrives, never transplant a previous world's confirmation.
    if not run and newcomers and state then run = scope() end
    if not witnessed and state == "alive" and run and run == scope() then witnessed = true end
end

function M.spawn()
    M.cancel()
    run, witnessed, newcomers, finished = scope(), false, {}, false
    -- This cumulative count is a veto on partial restore, never a death vote.
    missing, logged = {}, {}
    required = tonumber(GlobalsGetValue("ew_player_count","1"))
    M.observe()
end

function M.new_peer(p)
    if newcomers and p and p.peer_id then newcomers[p.peer_id] = true end
    M.cancel()
end

function M.left(peer)
    M.cancel()
    -- Losing the last known survivor is not a death notification.
    if ctx.is_host and local_state() ~= "alive" then missing[peer] = true end
end

local function dead_party()
    if not required or not ctx.foxy_party_members or required < 1 or local_state() ~= "dead" or not run or scope() ~= run then return false end
    for id in pairs(missing) do
        if not ctx.foxy_party_members[id] then return false end
    end
    local present = 1
    for id in pairs(ctx.foxy_party_members) do
        if id ~= ctx.my_id and not ctx.players[id] then return false end
    end
    for id, p in pairs(ctx.players) do
        if id ~= ctx.my_id then
            if not ctx.foxy_party_members[id] or (ctx.foxy_await_welcome and ctx.foxy_await_welcome[id])
                or not body(p) or not p.status or p.status.is_alive ~= false then return false end
            if not newcomers[id] then present = present + 1 end
        end
    end
    return present >= required or defer("previous participants missing")
end

net.net_handling.mod[probe] = function(peer, msg)
    if ctx.is_host or peer ~= ctx.host_id or not run or type(msg) ~= "table" or msg.run ~= run
        or scope() ~= run or type(msg.token) ~= "string" or #msg.token > 96 then return end
    local dead = local_state() == "dead"
    permit = dead and ticket(msg.token) or nil
    net.send_to_peer(peer, answer, {run=run, token=msg.token, dead=dead, witnessed=witnessed}, true)
end

net.net_handling.mod[answer] = function(peer, msg)
    if not ctx.is_host or not pending or type(msg) ~= "table" or msg.run ~= run or msg.token ~= pending.token
        or not pending.wait[peer] or pending.revision ~= ctx.foxy_party_revision then return end
    if msg.dead ~= true then M.cancel() return end
    pending.wait[peer] = nil
    if msg.witnessed == true then pending.witnessed = true end
end

function M.authorized(peer, key, token)
    local now = GameGetFrameNum()
    if peer ~= ctx.host_id or not run or key ~= run or scope() ~= run or not permit or permit.token ~= token
        or permit.revision ~= ctx.foxy_party_revision or now < permit.frame or now - permit.frame >= 120
        or local_state() ~= "dead" or ctx.my_player.entity ~= permit.entity then return false end
    permit = nil
    return true
end

function M.tick(finish)
    if not ctx.is_host or ctx.my_id ~= ctx.host_id or finished or not run then return end
    local now = GameGetFrameNum()
    if not countdown and now % 60 ~= 15 then return end
    if not dead_party() then M.cancel() return end
    if not countdown or now < countdown.last or countdown.revision ~= ctx.foxy_party_revision then
        M.cancel()
        countdown = {start=now, last=now, revision=ctx.foxy_party_revision}
        return
    end
    countdown.last = now
    if now < countdown.start + 120 then return end
    if not pending then
        serial = serial + 1
        local token = now .. "-" .. serial .. "-" .. string.format("%.9f",GameGetRealWorldTimeSinceStarted())
        pending = {token=token, revision=countdown.revision, wait={}, start=now, witnessed=witnessed}
        for id in pairs(ctx.players) do
            if id ~= ctx.my_id then
                pending.wait[id] = true
                net.send_to_peer(id, probe, {run=run, token=token}, true)
            end
        end
    end
    if now - pending.start >= 120 then M.cancel() return defer("owner confirmation timed out") end
    if next(pending.wait) then return end
    -- A cold start containing only hearts cannot prove the last living
    -- participant died. The proxy still offers explicit confirmed End Run.
    if not pending.witnessed then M.cancel() return defer("no living player observed since load") end
    permit, finished = ticket(pending.token), true
    print("Foxy EW: all-dead confirmed by current party")
    finish("No players are alive", run, pending.token)
end

return M
