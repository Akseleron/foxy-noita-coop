local ffi = require("ffi")
local world_ffi = require("noitapatcher.nsew.world_ffi")

-- util.add_cross_call("make_ephemerial", ewext.make_ephemerial)

local initial_world_state_entity

local module = {}

local log = false

local bypass_cache = false

-- DES normally keeps EntityData (including native component IDs) between
-- frames. Personal stock and heart transport are also manipulated by Lua,
-- outside DES's cache-aware EntityHandle methods: those component IDs can
-- become invalid. Refresh at the native update boundary for these modes,
-- retaining the optimized native cache *within* that update. This uses the
-- existing DLL API, works with the same DLL on Windows and Proton, and does
-- not persistently overwrite the user's full cache-bypass setting.
local function refresh_native_snapshot()
    if bypass_cache then return end
    local options = ctx.proxy_opt
    if options and (options.game_mode == "local_health" and options.no_notplayer
        or GameHasFlagRun("ew_foxy_personal_shops") or GameHasFlagRun("ew_foxy_boss_stock_v1")) then
        -- EntityManager::set_bypass_cache clears snapshots even when the flag
        -- stays false. Calling it once here is not enabling slow debug mode.
        ewext.set_bypass_cache(false)
    end
end

-- Used in ewext
EwextSerialize = util.serialize_entity
EwextDeserialize = util.deserialize_entity
EwextPrintError = util.print_error
function EwextAddInitLuaComponent(entity, file)
    local chests = dofile_once("mods/quant.ew/files/system/world_wands/chest_scripts.lua")
    if chests[file] then
        -- Use a different script path from the engine's pickup callback.
        -- Its cached scope can already contain our on_open wrapper.
        return EntityAddComponent2(entity, "LuaComponent", {
            _tags = "ew_foxy_chest_replay",
            script_source_file = "mods/quant.ew/files/resource/cbs/chest_replay.lua",
            execute_on_added = true,
            execute_every_n_frame = -1,
            remove_after_executed = true,
            call_init_function = false,
        })
    end
    return EntityAddComponent2(entity, "LuaComponent", {
        script_source_file = file,
        execute_on_added = true,
        call_init_function = true,
    })
end

function module.on_world_initialized()
    initial_world_state_entity = GameGetWorldStateEntity()
    ewext.on_world_initialized()
    local grid_world = world_ffi.get_grid_world()
    local chunk_map = grid_world.vtable.get_chunk_map(grid_world)
    grid_world = tonumber(ffi.cast("intptr_t", grid_world))
    chunk_map = tonumber(ffi.cast("intptr_t", chunk_map))
    local material_list = tonumber(ffi.cast("intptr_t", world_ffi.get_material_ptr(0)))
    ewext.init_particle_world_state(grid_world, chunk_map, material_list)
    ewext.module_on_world_init()
    log = ModSettingGet("quant.ew.log_performance") or false
    ewext.set_log(log)
    bypass_cache = ModSettingGet("quant.ew.cache") or false
    ewext.set_bypass_cache(bypass_cache)
end

function module.on_biome_ready()
    module.on_world_initialized()
    for peer, data in pairs(ctx.players) do
        if data.entity and data.entity ~= 0 and EntityGetIsAlive(data.entity) then
            ewext.register_player_entity(peer, data.entity)
        end
    end
end

local function oh_another_world_state(entity)
    print("Another world state: " .. entity)
    GamePrint("Another World State Entity detected")
    GamePrint("Do a 'mods > restart with enabled mods' to avoid a crash")
    util.make_ephemerial(entity)
end

function module.on_client_spawned(peer_id, player_data)
    ewext.register_player_entity(peer_id, player_data.entity)
end

function module.on_local_player_spawn()
    ewext.register_player_entity(ctx.my_id, ctx.my_player.entity)
    initial_world_state_entity = GameGetWorldStateEntity()
    for _, ent in ipairs(EntityGetWithTag("world_state")) do
        if ent ~= GameGetWorldStateEntity() then
            oh_another_world_state(ent)
        end
    end
    EntitySetTransform(GameGetWorldStateEntity(), 0, 0)
end

local function fw_button(label)
    return imgui.Button(label, imgui.GetWindowWidth() - 15, 20)
end

local function bench_fn_lua()
    local start = GameGetRealWorldTimeSinceStarted()
    for i = 1, 10000 do
        local player = EntityGetClosestWithTag(0, 0, "player_unit")
        EntitySetTransform(player, 0, 0, 0, 1, 1)
    end
    local elapsed = GameGetRealWorldTimeSinceStarted() - start
    GamePrint(elapsed * 1000000)
end

function module.on_draw_debug_window(imgui)
    if imgui.CollapsingHeader("ewext") then
        if fw_button("test_fn") then
            ewext.test_fn()
        end
        if fw_button("bench") then
            ewext.bench_fn()
            bench_fn_lua()
        end
    end
end

function module.on_world_update()
    -- These only change when the player is in the settings menu; polling them
    -- every frame is a string-keyed engine lookup per setting per frame.
    if GameGetFrameNum() % 60 == 0 then
        local temp = ModSettingGet("quant.ew.log_performance") or false
        if temp ~= log then
            log = temp
            ewext.set_log(log)
        end
        temp = ModSettingGet("quant.ew.cache") or false
        if temp ~= bypass_cache then
            bypass_cache = temp
            ewext.set_bypass_cache(bypass_cache)
        end
    end
    if GameGetWorldStateEntity() ~= initial_world_state_entity then
        oh_another_world_state(GameGetWorldStateEntity())
        initial_world_state_entity = GameGetWorldStateEntity()
    end
    refresh_native_snapshot()
    -- Only the guest sends periodic requests for unowned entities over
    -- the network. A protected body cannot take on new responsibilities.
    local level = 0
    if not ctx.is_host and ctx.proxy_opt then
        if ctx.recovery_guard_active or ctx.proxy_opt.foxy_recovering then
            level = -1
        else
            local pressure = tonumber(ctx.proxy_opt.foxy_net_pressure)
            if pressure == 2 or pressure == 3 then level = pressure end
        end
    end
    ewext.module_on_world_update(level)
end

function module.on_new_entity(arr)
    refresh_native_snapshot()
    ewext.module_on_new_entity(arr, #arr)
end

function module.on_projectile_fired(
    shooter_id,
    projectile_id,
    initial_rng,
    position_x,
    position_y,
    target_x,
    target_y,
    send_message,
    unknown1,
    multicast_index,
    unknown3
)
    ewext.module_on_projectile_fired(
        shooter_id,
        projectile_id,
        initial_rng,
        position_x,
        position_y,
        target_x,
        target_y,
        multicast_index
    )
end

return module
