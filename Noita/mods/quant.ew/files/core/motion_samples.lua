-- Count the existing pose stream. No probes, RPCs or player identifiers on
-- the wire. Slots are local to this world and never reused by a different peer.
local M = {}
local slots, last_slot = {}, 0
local started, first_frame
local function clear_casts(p)
    p.foxy_casts, p.foxy_projectiles, p.foxy_peak = 0, 0, 0
    p.foxy_bolt_frame, p.foxy_bolts = nil, 0
end

local function clear(p)
    clear_casts(p)
    p.foxy_motion, p.foxy_diag_slot, p.foxy_load = nil, nil, nil
    p.foxy_diag_last_sync, p.foxy_diag_fps_at = nil, nil
end

function M.reset()
    slots, last_slot, started, first_frame = {}, 0, nil, nil
    ctx.foxy_load_paused_at = nil
    for _, p in pairs(ctx.players or {}) do clear(p) end
end

-- Valid coordinates only. Inputs can continue without a position, e.g.
-- during polymorph. A static position is not proof of keyboard inactivity.
function M.position(p, pos, now)
    local s = p.foxy_motion
    if not s then
        s = { count = 0, since = now }
        p.foxy_motion = s
    end
    if not s.since then s.since = now end
    local prev = p.foxy_diag_last_sync
    if prev and now >= prev then
        s.gap = math.max(s.gap or 0, now - prev)
        if s.x ~= pos.x or s.y ~= pos.y then s.moving = 1
        elseif not s.moving then s.moving = 0 end
    end
    s.x, s.y = pos.x, pos.y
    s.count = s.count + 1
    p.foxy_diag_last_sync = now
end

-- Keep the diagnostic log continuous across gaps, but do not display a
-- partial five-second sample as the new occupant's current workload.
function M.rejoined(p)
    p.foxy_load = nil
    if p.foxy_motion then p.foxy_motion.since = nil end
end

local function ms(delta)
    if not delta or not (delta >= 0) then return -1 end
    return math.min(3600000, math.floor(1000 * delta + 0.5))
end

local function emit(p, slot, now, duration, local_rate)
    p.foxy_diag_slot = slot
    local s = p.foxy_motion
    local age = p.foxy_diag_last_sync and now - p.foxy_diag_last_sync
    local fps, fps_age = -1, -1
    if slot == 0 then
        fps, fps_age = local_rate, 0
    elseif p.foxy_diag_fps_at and p.foxy_diag_fps_at <= now then
        -- Only a validated rpc.update_fps sets this clock. The initial 60
        -- used by movement code is not an observation.
        fps, fps_age = p.fps, ms(now - p.foxy_diag_fps_at)
    end
    local hz = math.min(10000, math.floor((s and s.count or 0) / duration + 0.5))
    local gap = math.max(ms(age), ms(s and s.gap))
    local moving = s and s.moving or -1
    local casts = math.min(9999999, p.foxy_casts or 0)
    local projectiles = math.min(9999999, p.foxy_projectiles or 0)
    local peak = math.min(9999999, p.foxy_peak or 0)
    -- Same five-second counters as the local log. Do not mix a partial
    -- join, a blocked run or a long pause into a fresh HUD window.
    if p.dc then
        M.rejoined(p)
    elseif s and s.since and s.since <= now - duration + .1 and duration <= 5.25
        and (not ctx.foxy_load_paused_at or ctx.foxy_load_paused_at < now - duration) then
        local view = p.foxy_load or {}
        view.at, view.duration = now, duration
        view.hz, view.gap, view.count = hz, gap, s.count
        view.casts, view.projectiles, view.peak = casts, projectiles, peak
        p.foxy_load = view
    else
        p.foxy_load = nil
    end
    if s then s.count, s.gap, s.moving = 0, nil, nil end
    -- Decimal fields: slot, FPS, FPS age (ms), last pose age (ms), poses/s,
    -- max gap incl. silence (ms), changed position, disconnected, window (ms).
    -- -1 means unknown. This is reception time, not one-way network latency.
    -- Tail: dispatched casts, projectile callbacks and largest per-frame batch.
    -- A failed local diagnostic send must never abort a gameplay hook.
    pcall(net.proxy_send, "foxy_motion_sample", table.concat({
        slot, fps, fps_age, ms(age), hz, gap, moving, p.dc and 1 or 0, ms(duration),
        casts, projectiles, peak
    }, " "))
    clear_casts(p)
end

function M.tick(now, frame)
    if started and (now < started or frame < first_frame) then M.reset() end
    if ctx.recovery_guard_active or (ctx.proxy_opt and ctx.proxy_opt.foxy_recovering) then
        ctx.foxy_load_paused_at = now
    end
    if not started then
        started, first_frame = now, frame
        return
    end
    local duration = now - started
    if duration < 5 then return end
    local local_rate = math.min(1000, math.floor((frame - first_frame) / duration + 0.5))
    started, first_frame = now, frame
    -- No per-frame traversal, and only a local game -> proxy command.
    for peer, p in pairs(ctx.players) do
        local slot = peer == ctx.my_id and 0 or slots[peer]
        if not slot and last_slot < 65535 then
            last_slot = last_slot + 1
            slot, slots[peer] = last_slot, last_slot
        end
        if slot then emit(p, slot, now, duration, local_rate) end
    end
end

return M
