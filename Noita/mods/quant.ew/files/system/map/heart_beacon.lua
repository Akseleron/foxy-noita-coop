-- Alternate-health hearts are real player entities but a guest's replica
-- can be missing, late, or inside another player's inventory. Send the
-- living statue's position from its owner, separately from replica drawing.
local M = {}
local statue = dofile_once("mods/quant.ew/files/system/map/statue_position.lua")
local key = "foxy.ew.heart_beacon.v1"
if net.map_messages then net.map_messages(key) end
local received, displayed = {}, {}
local was_heart
local last_sent = -1000
local last_reliable = -1000

local function coordinate(n)
    return type(n) == "number" and n == n and math.abs(n) < 1000000
end

function M.reset()
    received, displayed = {}, {}
    was_heart = nil
    last_sent, last_reliable = -1000, -1000
end

function M.forget(peer)
    received[peer], displayed[peer] = nil, nil
end

function M.receive(peer, v)
    if not ctx.ready or ctx.run_ended or ctx.proxy_opt.pvp or type(peer) ~= "string" or peer == ctx.my_id then
        return
    end
    if ctx.players and ctx.players[peer] and ctx.players[peer].dc then return end
    if type(v) ~= "table" or type(v[3]) ~= "number" or v[3] < 0 or v[3] >= 2^31 or v[3] % 1 ~= 0 then
        return
    end
    local now = GameGetFrameNum()
    local last = received[peer]
    if last and now - last.frame <= 150 and v[3] <= last.seq then
        return
    end
    if v[1] == false then
        received[peer] = { frame = now, active = false, seq = v[3] }
        displayed[peer] = nil
    elseif coordinate(v[1]) and coordinate(v[2]) then
        received[peer] = { frame = now, active = true, x = v[1], y = v[2], seq = v[3] }
    end

end

function M.send_update()
    if not ctx.ready or ctx.run_ended or ctx.proxy_opt.pvp or not ctx.my_player then return end
    local ent = ctx.my_player.entity
    if not ent or ent == 0 or not EntityGetIsAlive(ent) then return end
    local heart = statue.is_statue(ent)
    local now = GameGetFrameNum()
    if heart then
        if was_heart ~= true or now - last_sent >= 6 then
            local x, y = statue.position(ent)
            if not coordinate(x) or not coordinate(y) then return end
            local reliable = was_heart ~= true or now - last_reliable >= 90
            net.send(key, { x, y, now }, reliable)
            last_sent = now
            if reliable then last_reliable = now end
            was_heart = true
        end
    elseif was_heart == true then
        net.send(key, { false, false, now }, true)
        was_heart = false
    end
end

function M.remote_position(peer, data)
    if ctx.proxy_opt.pvp or ctx.run_ended then return end
    if data.dc then M.forget(peer); return end
    local entity = data.entity
    -- The reliable polymorph packet can arrive before the beacon-clear packet.
    -- A live hostile ghost replica overrides any older heart position.
    local live = entity and entity ~= 0 and EntityGetIsAlive(entity)
    if live and EntityHasTag(entity, "ew_foxy_timeout_ghost") then
        -- Retain the sequence fence but discard the old coordinates even
        -- if the ghost despawns before the reliable clear reaches us.
        if received[peer] then received[peer].active = false end
        displayed[peer] = nil
        return
    end
    local info = received[peer]
    local now = GameGetFrameNum()
    if info and now - info.frame <= 150 then
        if not info.active then return end
    else
        info = nil
    end
    if live and statue.is_statue(entity) then
        local x, y = statue.position(data.entity)
        if coordinate(x) and coordinate(y)
            and (not info or (x-info.x)^2 + (y-info.y)^2 <= 48^2) then
            -- In view use exactly the rendered entity/carrier, not network snapshots.
            displayed[peer] = { x=x, y=y, frame=now }
            return x, y
        end
    end
    if not info then displayed[peer] = nil; return end
    local p = displayed[peer]
    local dx, dy = p and info.x - p.x or 0, p and info.y - p.y or 0
    local elapsed = p and now-p.frame or 99
    if not p or elapsed > 30 or dx*dx+dy*dy > 128^2
        or check_parallel_pos(p.x) ~= check_parallel_pos(info.x) then
        p = { x=info.x, y=info.y, frame=now }
        displayed[peer] = p
    elseif elapsed > 0 then
        local a = 1 - 0.64 ^ elapsed
        p.x, p.y, p.frame = p.x + dx*a, p.y + dy*a, now
    end
    return p.x, p.y
end

net.net_handling.mod[key] = M.receive

return M
