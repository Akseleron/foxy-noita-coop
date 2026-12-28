local gui = GuiCreate()
local module = {}
local beacon = dofile_once("mods/quant.ew/files/system/map/heart_beacon.lua")
local heart = "mods/quant.ew/files/system/heart_statue/heart_statue.png"
local ghost = "mods/quant.ew/files/system/map/icon_notplayer.png"
local last_coords = {}

local pvp
if ctx.proxy_opt.pvp then
    pvp = dofile_once("mods/quant.ew/files/system/pvp/pvp.lua")
end

local function forget(peer)
    last_coords[peer] = nil
end
module.on_peer_leave = forget
module.on_peer_game_closed = forget
module.on_world_initialized = function() last_coords = {} end
module.on_biome_ready = module.on_world_initialized

local function target(peer, player, frame)
    if player.dc then
        forget(peer)
        return
    end
    if peer == ctx.my_id and (not ctx.spectating_over_peer_id or ctx.spectating_over_peer_id == peer) then
        return
    end
    if pvp and (pvp.hm_y ~= nil or not pvp.players_by_floor[pvp.floor]
        or not pvp.players_by_floor[pvp.floor][peer]) then return end

    local x, y = beacon.remote_position(peer, player)
    if x then
        forget(peer)
        return x, y, heart
    end
    local e = player.entity
    if not e or e == 0 or not EntityGetIsAlive(e) or EntityHasTag(e, "polymorphed_cessation")
        or EntityHasTag(e, "heart_statue") then
        -- A clear may beat replacement of the physical heart. Never turn
        -- that remaining entity into either an ally arrow or a hostile dot.
        forget(peer)
        return
    end
    local timed = EntityHasTag(e, "ew_foxy_timeout_ghost")
    local hostile = timed or EntityHasTag(e, "ew_notplayer")
    if hostile and ctx.proxy_opt.no_notplayer and not timed then return end
    if not hostile and EntityHasTag(e, "polymorphed_player") then return end

    x, y = EntityGetTransform(e)
    local pos = last_coords[peer]
    if not x or not y or x ~= x or y ~= y or math.abs(x) >= 1000000 or math.abs(y) >= 1000000
        or (x == 0 and y == 0) then
        -- A one-frame bad transform must not resurrect coordinates from a
        -- previous body, life or map. Only bridge short gaps on the same form.
        if not pos or pos.entity ~= e or pos.hostile ~= hostile or frame - pos.frame > 30 then return end
        x, y = pos.x, pos.y
    else
        if not pos then pos = {}; last_coords[peer] = pos end
        pos.entity, pos.hostile, pos.x, pos.y, pos.frame = e, hostile, x, y, frame
    end
    return x, y, hostile and ghost or nil
end

-- Intersect the actual screen rectangle in GUI units, including at a corner.
-- Keep distinct margins for a carrier's arrow, the heart and a revive target.
local function edge(dx, dy, hw, hh, inset)
    local k = math.min((hw - inset) / math.max(math.abs(dx), 0.001),
                       (hh - inset) / math.max(math.abs(dy), 0.001))
    return hw + dx * k, hh + dy * k
end

function module.on_world_update()
    local me = ctx.my_player and ctx.my_player.entity
    if not me or me == 0 or ctx.run_ended or not EntityGetIsAlive(me)
        or ModSettingGet("quant.ew.disable_arrows") then return end
    if EntityHasTag(me, "polymorphed") and not EntityHasTag(me, "ew_notplayer") then return end
    GuiStartFrame(gui)
    GuiZSet(gui, 10)
    local w, h = GuiGetScreenDimensions(gui)
    local span = (tonumber(MagicNumbersGetValue("VIRTUAL_RESOLUTION_X")) or 0)
        + (tonumber(MagicNumbersGetValue("VIRTUAL_RESOLUTION_OFFSET_X")) or 0)
    local cx, cy = GameGetCameraPos()
    if not w or not h or w < 48 or h < 48 or span <= 0 or not cx or not cy then return end
    local hw, hh, pixels = w / 2, h / 2, w / span
    local done, frame = GameHasFlagRun("ending_game_completed"), GameGetFrameNum()
    local id = 2
    for peer, player in pairs(ctx.players) do
        local x, y, icon = target(peer, player, frame)
        if not x then goto continue end
        if icon and (done or check_parallel_pos(x) ~= check_parallel_pos(cx)) then goto continue end
        local dx, dy = (x - cx) * pixels, (y - cy) * pixels
        local outside = math.abs(dx) >= hw or math.abs(dy) >= hh
        if icon == heart then
            local sx, sy = hw + dx, hh + dy - 19 * pixels
            if outside then sx, sy = edge(dx, dy, hw, hh, 23) end
            -- Upright 14x13 heart, including just inside the upper border.
            sx, sy = math.min(w - 14, math.max(0, sx - 7)), math.min(h - 13, math.max(0, sy - 6))
            GuiImage(gui, id, sx, sy, heart, 1, 1, 0)
        elseif not outside then
            goto continue
        elseif icon == ghost then
            local sx, sy = edge(dx, dy, hw, hh, 23)
            GuiImage(gui, id, sx - 5.25, sy - 5.25, ghost, 1, 1.5, 0)
        else
            local sx, sy = edge(dx, dy, hw, hh, 10)
            local distance = math.sqrt(dx * dx + dy * dy) / pixels
            local scale = math.max(0.42, 0.75 - math.atan((distance - h / pixels) / 1280) / math.pi)
            local angle = math.atan2(dy, dx) + math.pi / 2
            -- Noita rotates around the upper-left origin of the 13x13 image.
            local a, b = 6.5 * scale * math.cos(angle), 6.5 * scale * math.sin(angle)
            local arrow = "mods/quant.ew/files/system/player/tmp/" .. peer .. "_arrow.png"
            GuiImage(gui, id, sx - a + b, sy - a - b, arrow, 1, scale, 0, angle)
        end
        id = id + 1
        ::continue::
    end
end

return module
