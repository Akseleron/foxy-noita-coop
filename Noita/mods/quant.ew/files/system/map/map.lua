ModLuaFileAppend("data/scripts/perks/map.lua", "mods/quant.ew/files/system/map/append.lua")

local statue = dofile_once("mods/quant.ew/files/system/map/statue_position.lua")
local beacon = dofile_once("mods/quant.ew/files/system/map/heart_beacon.lua")
local nav = dofile_once("mods/quant.ew/files/system/heart_statue/point_navigation.lua")
local revival
if ctx.proxy_opt.no_notplayer then revival=dofile_once("mods/quant.ew/files/system/heart_statue/revive_rules.lua") end
local statue_icon = "mods/quant.ew/files/system/heart_statue/heart_statue.png"

util.add_cross_call("ew_place_player_on_map", function()
    if ctx.run_ended or ctx.my_player == nil or ctx.my_player.entity == nil then
        return
    end
    local me = ctx.my_player.entity
    if me == 0 or not EntityGetIsAlive(me) then return end
    local my_x, my_y = EntityGetTransform(me)
    if my_x == nil or my_y == nil then
        return
    end
    local my_pw = check_parallel_pos(my_x)
    if revival then nav.draw_map(my_x,my_y,revival.map_points(my_x,my_y)) end
    local hearts = {}
    for peer_id, data in pairs(ctx.players) do
        if data.dc then goto continue end
        local entity = data.entity
        local x, y = beacon.remote_position(peer_id, data)
        local is_statue = x ~= nil and y ~= nil
        if not is_statue then
            if entity == nil or entity == 0 or not EntityGetIsAlive(entity)
                or EntityHasTag(entity, "polymorphed_cessation") or statue.is_statue(entity) then
                goto continue
            end
            x, y = EntityGetTransform(entity)
        end
        if x ~= nil and y ~= nil then
            local pw, mx = check_parallel_pos(x)
            if pw == my_pw then
                local map_x, map_y = 0, 10 * 512
                local scale = 512 / 6.0
                local dx = math.min(math.max((map_x - mx) / scale, -420), 420)
                local dy = math.min(math.max((map_y - (y - 4)) / scale, -240), 240)
                local px, py = my_x - dx * 0.5, my_y - dy * 0.5
                if is_statue then
                    hearts[#hearts + 1] = { px, py }
                else
                    local dead = EntityHasTag(entity, "ew_notplayer")
                        or EntityHasTag(entity, "ew_foxy_timeout_ghost")
                    local image = dead and "mods/quant.ew/files/system/map/icon_notplayer.png"
                        or "mods/quant.ew/files/system/player/tmp/" .. peer_id .. "_map.png"
                    GameCreateSpriteForXFrames(image, px, py, true, 0, 0, 1, true)
                end
            end
        end
        ::continue::
    end
    -- Draw last so a carrier's regular marker cannot cover the heart.
    for _, p in ipairs(hearts) do
        GameCreateSpriteForXFrames(statue_icon, p[1], p[2], true, 0, 0, 1, true)
    end
end)

return {
    on_world_initialized = beacon.reset,
    on_biome_ready = beacon.reset,
    on_peer_leave = beacon.forget,
    on_peer_game_closed = beacon.forget,
    on_world_update = beacon.send_update,
}
