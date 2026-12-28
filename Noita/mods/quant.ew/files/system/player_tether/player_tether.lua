local wire = dofile_once("mods/quant.ew/files/core/wire_fields.lua")
local rpc = net.new_rpc_namespace()

local tether = {}

local tether_length

local tether_length_2

local tether_length_3

local ignore_tower = false
local moving_to_tower
local tower_due = 0
local pending_tower, resume_after
local movement_epoch = 0

local function paused()
    return not ctx.is_host and (ctx.recovery_guard_active or ctx.proxy_opt.foxy_recovering)
end

local function current_body(entity)
    return not ctx.run_ended and not ctx.biome_pending and ctx.my_player
        and entity and entity ~= 0 and ctx.my_player.entity == entity and EntityGetIsAlive(entity)
end

-- player_sync stamps only valid position packets. A heartbeat or a
-- keyboard packet from one peer cannot refresh another peer's position.
local function fresh_position(player)
    return not resume_after or (player.foxy_diag_last_sync and player.foxy_diag_last_sync > resume_after)
end

function tether.is_in_box(x1, x2, y1, y2, x, y)
    return x1 < x and x < x2 and y1 < y and y < y2
end

function tether.not_in_normal_area(x, y)
    return not (-5646 < x and x < 5120 and -1400 < y and y < 14336)
        and not tether.is_in_box(5632, 7168, 14336, 15872, x, y)
end

function tether.position_to_area_number(x, y, is_dead)
    if np.GetGameModeNr() == 2 then
        if y < 1199 then
            return 1, 1199
        elseif y < 3759 then
            return 2, 3759
        elseif y < 6319 then
            return 3, 6319
        elseif y < 10415 then
            return 4, 10415
        elseif y < 12975 and (x < 2726 or x > 4135 or y < 12800) then
            return 5
        elseif tether.is_in_box(5632, 7168, 14336, 15872, x, y) then
            return 11
        elseif not tether.is_in_box(3000, 4200, 12800, 13500, x, y) then
            return 6
        else
            return 7
        end
    elseif tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) > 0 then
        if y < 1199 then
            return 1, 1199
        elseif y < 2735 then
            return 2, 2735
        elseif y < 6319 then
            return 3, 6319
        elseif y < 10415 then
            return 4, 10415
        elseif y < 12975 and (x < 2726 or x > 4135 or y < 12800) then
            return 5
        elseif tether.is_in_box(5632, 7168, 14336, 15872, x, y) then
            return 11
        elseif not tether.is_in_box(3000, 4200, 12800, 13500, x, y) then
            return 6
        else
            return 7
        end
    else
        if tether.is_in_box(3584 - 512, 3584 + 1024, 512, 3584, x, y) and is_dead then
            return 3, 4783
        elseif y < 1199 then
            return 1, 1199
        elseif y < 2735 then
            return 2, 2735
        elseif y < 4783 then
            return 3, 4783
        elseif y < 6319 then
            return 4, 6319
        elseif y < 8367 then
            return 5, 8367
        elseif y < 10415 then
            return 6, 10415
        elseif y < 12975 and (x < 2726 or x > 4135 or y < 12800) then
            return 7
        elseif tether.is_in_box(5632, 7168, 14336, 15872, x, y) then
            return 11
        elseif not tether.is_in_box(3000, 4200, 12800, 13500, x, y) then
            return 8
        else
            return 9
        end
    end
end

local function new_pos(given)
    if given ~= nil then
        return -678, given + 149
    else
        return 1914, 13119
    end
end

local function in_normal_hm(list, x, y)
    local x1 = -1024
    local x2 = 512
    local dy = 338
    for _, y1 in ipairs(list) do
        if tether.is_in_box(x1, x2, y1, y1 + dy, x, y) then
            return true
        end
    end
    return false
end

local function not_in_hm(x, y)
    if np.GetGameModeNr() == 2 then
        local list = { 1198, 3758, 6318, 10414 }
        local in_hm = in_normal_hm(list, x, y)
        return not in_hm,
            not (in_hm or tether.is_in_box(1536, 2726, 12798, 13312, x, y)) or tether.is_in_box(
                5632,
                7168,
                14336,
                15872,
                x,
                y
            ) --final room
    elseif tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) > 0 then
        local list = { 1198, 2734, 6318, 10414 }
        local in_hm = in_normal_hm(list, x, y)
        return not in_hm,
            not (in_hm or tether.is_in_box(1536, 2726, 12798, 13312, x, y)) or tether.is_in_box(
                5632,
                7168,
                14336,
                15872,
                x,
                y
            ) --final room
    else
        local list = { 1198, 2734, 4782, 6318, 8366, 10414 }
        local in_hm = in_normal_hm(list, x, y)
        return not in_hm,
            not (
                    in_hm
                    or tether.is_in_box(1536, 2726, 12798, 13312, x, y) --last holy mountain
                    or tether.is_in_box(-4634, -4054, 2006, 2580, x, y) --meditation cube
                    or tether.is_in_box(-4060, -3656, 5078, 5660, x, y) --eye room
                    or tether.is_in_box(3578, 4080, 4048, 4640, x, y) --snow room
                    or tether.is_in_box(8700, 11300, 3550, 10240, x, y) --tower
                    or tether.is_in_box(5632, 7168, 14336, 15872, x, y) --final room
                )
    end
end

local no_tether = false

local function is_suitable_target(entity)
    return EntityGetIsAlive(entity) and not EntityHasTag(entity, "polymorphed")
end

local function set_tether_length(length, entity)
    for _, child in ipairs(EntityGetAllChildren(entity) or {}) do
        if EntityGetName(child) == "ew_tether" then
            local emmiter = EntityGetFirstComponentIncludingDisabled(child, "ParticleEmitterComponent")
            ComponentSetValue2(emmiter, "area_circle_radius", length, length + 2)
            ComponentSetValue2(emmiter, "count_min", length * 256 / (2048 + 128))
            ComponentSetValue2(emmiter, "count_max", length * 512 / (2048 + 128))
            break
        end
    end
end

local function tether_enable(to_enable, entity)
    if entity ~= nil and EntityGetIsAlive(entity) then
        local found = false
        for _, child in ipairs(EntityGetAllChildren(entity) or {}) do
            if EntityGetName(child) == "ew_tether" then
                local emmiter = EntityGetFirstComponentIncludingDisabled(child, "ParticleEmitterComponent")
                EntitySetComponentIsEnabled(child, emmiter, to_enable)
                found = true
                break
            end
        end
        if not found then
            local child = EntityLoad("mods/quant.ew/files/system/player_tether/zone_entity.xml")
            EntityAddChild(entity, child)
            local emmiter = EntityGetFirstComponentIncludingDisabled(child, "ParticleEmitterComponent")
            EntitySetComponentIsEnabled(child, emmiter, to_enable)
            if tether_length_3 ~= nil then
                set_tether_length(tether_length_3, entity)
            end
        end
    end
end

-- The second placement compensates for slow terrain streaming. It must
-- never move a replacement body or survive even a short network pause.
local function place(entity, x, y)
    movement_epoch = movement_epoch + 1
    EntitySetTransform(entity, x, y)
end

local function move_twice(entity, x, y, delay, still_valid, tower)
    place(entity, x, y)
    local epoch = movement_epoch
    async(function()
        wait(delay)
        if tower and moving_to_tower == entity then moving_to_tower = nil end
        if epoch ~= movement_epoch or paused() or not current_body(entity)
            or (still_valid and not still_valid()) then return end
        EntitySetTransform(entity, x, y)
        local c = EntityGetFirstComponentIncludingDisabled(entity, "CharacterDataComponent")
        if c and c ~= 0 then ComponentSetValue2(c, "mVelocity", 0, -80) end
    end)
end

rpc.opts_reliable()
function rpc.teleport_to_tower()
    -- RPCs arrive before the guard has processed this tick's proxy flags.
    -- Keep the reliable event for its intended body until a safe update.
    local entity = ctx.my_player and ctx.my_player.entity
    if ignore_tower or moving_to_tower == entity then return end
    if current_body(entity) then pending_tower = entity end
end

local function deliver_tower()
    local entity = pending_tower
    pending_tower = nil
    if ignore_tower or not current_body(entity) then return end
    local x, y = EntityGetTransform(entity)
    if tether.is_in_box(9200, 11000, 8300, 9800, x, y) then return end
    moving_to_tower = entity
    move_twice(entity, 9740, 9100, 30, nil, true)
end

local was_not_hm = false

local was_notplayer = false

rpc.opts_reliable()
function rpc.give_new_length(new_range)
    if ctx.rpc_peer_id ~= ctx.host_id or not wire.number(new_range) or new_range < 0 then return end
    tether_length = new_range
    if new_range > 512 then
        tether_length_2 = new_range + 128
        tether_length_3 = math.max(tether_length_3 or 0, tether_length_2)
    else
        tether_length_2 = new_range
        tether_length_3 = new_range
    end
    local host_playerdata = player_fns.peer_get_player_data(ctx.host_id, true)
    if host_playerdata ~= nil and host_playerdata.entity ~= nil then
        if new_range == 0 then
            tether_enable(false, host_playerdata.entity)
        else
            tether_enable(true, host_playerdata.entity)
            set_tether_length(tether_length_3, host_playerdata.entity)
        end
    end
end

rpc.opts_reliable()
function rpc.request_tether()
    if ctx.is_host and tether_length ~= nil then rpc.give_new_length(tether_length) end
end

local wait_on_send
local next_request = 0

function tether.on_world_update()
    if pending_tower and not current_body(pending_tower) then pending_tower = nil end
    if paused() then
        -- Observe every frame, including a loss entirely between two scans.
        movement_epoch = movement_epoch + 1
        resume_after = GameGetRealWorldTimeSinceStarted and GameGetRealWorldTimeSinceStarted()
        return
    end
    if pending_tower then deliver_tower(); return end
    if GameGetFrameNum() % 10 == 7 then
        if ctx.is_host then
            local new_range = tonumber(ModSettingGet("quant.ew.tetherrange") or 0) or 0
            if tether_length ~= new_range and wire.number(new_range) and new_range >= 0 then
                if wait_on_send == nil then
                    wait_on_send = GameGetFrameNum() + 60
                elseif wait_on_send < GameGetFrameNum() then
                    wait_on_send = nil
                    tether_length = new_range
                    if new_range > 512 then
                        tether_length_2 = new_range + 128
                        tether_length_3 = tether_length_2
                        tether_enable(false, ctx.my_player.entity)
                    else
                        tether_length_2 = new_range
                        tether_length_3 = new_range
                        tether_enable(true, ctx.my_player.entity)
                        set_tether_length(tether_length_2, ctx.my_player.entity)
                    end
                    rpc.give_new_length(new_range)
                end
            end
        end
        if tether_length == 0 then
            return
        end
        if tether_length == nil then
            if not ctx.is_host and GameGetFrameNum() >= next_request and not ctx.proxy_opt.foxy_recovering then
                rpc.request_tether()
                next_request = GameGetFrameNum() + 180
            end
            return
        end
        local host_playerdata = player_fns.peer_get_player_data(ctx.host_id, true)
        if not host_playerdata or host_playerdata.dc or not current_body(ctx.my_player and ctx.my_player.entity) then return end
        if not fresh_position(host_playerdata) then return end
        if GameHasFlagRun("ending_game_completed") then
            if not no_tether then
                tether_enable(false, host_playerdata.entity)
                no_tether = true
            end
            return
        end
        if
            (ctx.proxy_opt.perma_death or ctx.proxy_opt.no_notplayer)
            and (not ctx.my_player.status.is_alive or not host_playerdata.is_alive)
        then
            return
        end
        local x2, y2 = EntityGetTransform(ctx.my_player.entity)
        if tether.is_in_box(9200, 11000, 4000, 8300, x2, y2) then
            ignore_tower = true
        end
        if
            np.GetGameModeNr() ~= 2
            and tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) == 0
            and tether.is_in_box(9200, 11000, 8300, 9800, x2, y2)
        then
            local any_not = false
            for peer, player in pairs(ctx.players) do
                local source = player.entity
                if source and source ~= 0 and not player.dc and fresh_position(player) and EntityGetIsAlive(source) then
                    local x, y = EntityGetTransform(source)
                    if not tether.is_in_box(9200, 11000, 4000, 9800, x, y) then
                        any_not = true
                    end
                    if tether.is_in_box(0, 1000, -2000, 0, x, y) then
                        move_twice(ctx.my_player.entity, 770, 900, 30, function()
                            return tether_length ~= 0 and ctx.players[peer] == player and player.entity == source
                                and not player.dc and EntityGetIsAlive(source)
                                and tether.is_in_box(0, 1000, -2000, 0, EntityGetTransform(source))
                        end)
                        return
                    end
                end
            end
            if any_not and GameGetFrameNum() >= tower_due and not ctx.proxy_opt.foxy_recovering then
                tower_due = GameGetFrameNum() + 60
                rpc.teleport_to_tower()
            end
            return
        end
        if ctx.my_id == ctx.host_id then
            return
        end
        if host_playerdata == nil or host_playerdata.entity == nil or not EntityGetIsAlive(host_playerdata.entity) then
            return
        end
        local x1, y1 = host_playerdata.pos_x, host_playerdata.pos_y
        if x1 == nil or x2 == nil then
            return
        end
        if
            host_playerdata == nil
            or (not is_suitable_target(host_playerdata.entity) and not (not tether.not_in_normal_area(x1, y1) and not tether.not_in_normal_area(
                x2,
                y2
            ) and tether.position_to_area_number(x1, y1) > tether.position_to_area_number(x2, y2)))
            or not is_suitable_target(ctx.my_player.entity)
        then
            if
                host_playerdata ~= nil
                and host_playerdata.entity ~= nil
                and EntityGetIsAlive(host_playerdata.entity)
            then
                no_tether = true
                tether_enable(false, host_playerdata.entity)
                was_notplayer = true
            end
            return
        end
        local host_pw = check_parallel_pos(x1)
        local my_pw = check_parallel_pos(x2)
        if host_pw ~= my_pw then
            return
        end
        local dx = x1 - x2
        local dy = y1 - y2
        local dist_sq = dx * dx + dy * dy
        local not_actual_hm, not_hm = not_in_hm(x1, y1)
        local _, i_not_in_hm = not_in_hm(x2, y2)
        local host_mx, host_my = host_playerdata.mouse_x, host_playerdata.mouse_y
        local dxm, dym = host_mx - x2, host_my - y2
        if
            x1 ~= nil
            and x2 ~= nil
            and (not_hm or (not not_actual_hm and y1 < y2))
            and i_not_in_hm
            and (tether_length < 512 or dxm * dxm + dym * dym > tether_length * tether_length / 2)
        then
            if
                host_playerdata.last_hit + 10 < GameGetFrameNum()
                and ctx.my_player.last_hit + 10 < GameGetFrameNum()
            then
                if no_tether then
                    tether_enable(true, host_playerdata.entity)
                    no_tether = false
                    if not was_not_hm or was_notplayer then
                        if tether_length > 512 then
                            tether_length_3 = math.max(math.sqrt(dist_sq) + 256, tether_length_2)
                            set_tether_length(tether_length_3 - 128, host_playerdata.entity)
                        end
                    end
                end
                if dist_sq > tether_length_3 * tether_length_3 then
                    local x, y = x1, y1
                    local my_pos, given = tether.position_to_area_number(x2, y2)
                    if
                        not tether.not_in_normal_area(x, y)
                        and not tether.not_in_normal_area(x2, y2)
                        and tether.position_to_area_number(x, y) > my_pos
                    then
                        x, y = new_pos(given)
                    end
                    if tether_length_3 > 1024 then
                        local source, range = host_playerdata.entity, tether_length
                        move_twice(ctx.my_player.entity, x, y, 40, function()
                            return tether_length == range and ctx.players[ctx.host_id] == host_playerdata
                                and not host_playerdata.dc and host_playerdata.entity == source
                                and EntityGetIsAlive(source) and host_playerdata.pos_x == x1 and host_playerdata.pos_y == y1
                        end)
                    else
                        place(ctx.my_player.entity, x, y)
                    end
                elseif tether_length_3 > tether_length_2 then
                    if tether_length > 512 then
                        tether_length_3 = math.max(math.min(tether_length_3, math.sqrt(dist_sq) + 256), tether_length_2)
                        set_tether_length(tether_length_3 - 128, host_playerdata.entity)
                    end
                end
            end
        else
            no_tether = true
            tether_enable(false, host_playerdata.entity)
        end
        was_not_hm = not_hm
        was_notplayer = false
    end
end

return tether
