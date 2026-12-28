local nxml = dofile_once("mods/quant.ew/files/lib/nxml.lua")
local uniq_flags = dofile_once("mods/quant.ew/files/system/uniq_flags/uniq_flags.lua")
local personal_shops = dofile_once("mods/quant.ew/files/system/shop_slots/personal.lua")
local world_shops = dofile_once("mods/quant.ew/files/system/shop_slots/world.lua")

local rpc = net.new_rpc_namespace()

local module = {}

util.copy_file_content("mods/quant.ew/files/system/wang_hooks/wang_scripts.csv", "data/scripts/wang_scripts.csv")

module.files_with_spawnhooks = {}

local files = ModTextFileGetContent("mods/quant.ew/files/system/wang_hooks/files_with_spawnhooks.txt")
if string.sub(files, -1, -1) ~= "\n" then
    files = files .. "\n"
end
for line in string.gmatch(files, "(.-)\n") do
    -- print("Interned", line)
    table.insert(module.files_with_spawnhooks, line)
end

local function detour_name(orig_fn_name)
    return "ew_detour_" .. orig_fn_name
end

local function generate_detour_fn(orig_fn_name)
    local detour_fn_name = detour_name(orig_fn_name)

    local detour_fn = "\n"
        .. "function "
        .. detour_fn_name
        .. [[(x, y, w, h, is_open_path)
    CrossCall("ew_wang_detour", EW_CURRENT_FILE, "]]
        .. orig_fn_name
        .. [[", x, y, w, h, is_open_path)
    end]]

    return detour_fn
end

local function generate_dummy_detour_fn(orig_fn_name)
    local detour_fn_name = detour_name(orig_fn_name)

    local detour_fn = "\n"
        .. "function "
        .. detour_fn_name
        .. "(x, y, w, h, is_open_path)"
        .. orig_fn_name
        .. [[(x, y, w, h, is_open_path)
    end]]

    return detour_fn
end

local allow_patching = {
    spawn_all_shopitems = { "data/scripts/biomes/mountain/mountain_hall.lua" },
    spawn_shopitem = {},
    spawn_statue = {},
    spawn_crate = {},
    spawn_brimstone = {},
    -- That one in lava lake.
    spawn_corpse = {},
    spawn_boss_limbs_trigger = {},
    spawn_spirit_spawner = {},
    spawn_dragonspot = {},
    spawn_gate = {},
    spawn_essence = {},
    spawn_friend = {},
    spawn_killer = {},
    spawn_hanging_prop = {},
    spawn_worm_deflector = {},
    spawn_potion_mimic_empty = {},
    spawn_potion_mimic = {},
    spawn_fish_many = {},
    spawn_book_barren = {},
    spawn_potion_beer = {},
    spawn_potion_milk = {},
    spawn_scorpion = {},
    --spawn_puzzle_potion_mimics = {},
    spawn_boss = {},
    spawn_book = {},
    spawn_secret = { "data/scripts/biomes/mountain_tree.lua" },
    spawn_fruit = {},
    spawn_specialshop = {},
    spawn_rock1 = {},
    spawn_rock2 = {},
    spawn_prize = {},
    spawn_physics_fungus = {},
    spawn_physics_acid_fungus = {},
    --spawn_chest = {},
    spawn_bbqbox = {},
    spawn_trapwand = {},
    spawn_turret = {},
    spawn_fungi = {},
    spawn_robots = {},
    spawn_nest = {},
    spawn_mouth = {},
    spawn_fungitrap = {},
    spawn_bunker = {},
    spawn_bunker2 = {},
    spawn_statue_hand = {},
    spawn_burning_barrel = {},
    spawn_electricity_trap = {},
    spawn_fish = {},
    --spawn_stones = {},
    --spawn_skulls = {},
    spawn_scavenger_party = {},
    load_furniture = {},
    load_furniture_bunk = {},
    spawn_bigfish = {},
    spawn_cook = {},
    spawn_ghost_crystal = {},
    spawn_rainbow_card = {},
    spawn_reward_wands = {},
    spawn_scavengers = {},
    spawn_small_animals = {},
    spawn_swing_puzzle_box = {},
    spawn_vasta_or_vihta = {},
    spawn_wheel = {},
    spawn_wheel_small = {},
    spawn_wheel_tiny = {},
    spawn_large_enemies = {},
    spawn_rubble = {},
    spawn_bones = {},
    spawn_barricade = {},
    spawn_rock = {},
    spawn_scorpions = {},
    --spawn_lamp = {},
    --spawn_lamp2 = {},
    --spawn_lamp_long = {},
}

local current_file

local function patch_fn(color, orig_fn_name)
    -- print(color, orig_fn_name)
    -- Seems like init is special and doesn't work with this detour approach.
    if orig_fn_name == "init" then
        return nil
    end

    if (allow_patching[orig_fn_name] == nil or util.contains(allow_patching[orig_fn_name], current_file))
        and not world_shops.needs_extra_detour(current_file, orig_fn_name) then
        return nil
    end

    local detour_fn_name = detour_name(orig_fn_name)
    local detour_fn = generate_detour_fn(orig_fn_name)

    local new_fn_call = "RegisterSpawnFunction( " .. color .. ', "' .. detour_fn_name .. '" )'
    local repl = new_fn_call .. "\n" .. detour_fn
    -- print(repl)
    return repl
end

local wang_scripts = ModTextFileGetContent("data/scripts/wang_scripts.csv")

local function patch_file(filename)
    --print("Patching", filename)
    local content = ModTextFileGetContent(filename)
    current_file = filename
    -- A textbook example of how to NOT use regular expressions.
    content = string.gsub(content, 'RegisterSpawnFunction[(][ ]?(.-), "(.-)"[ ]?[)]', patch_fn)
    content = content .. "\n" .. 'EW_CURRENT_FILE="' .. filename .. '"\n'
    -- .. "dofile_once('mods/quant.ew/files/system/wang_hooks/synced_pixel_scenes.lua')\n"

    for val in string.gmatch(wang_scripts, "ew_detour_(.-),") do
        -- print("Generating detour fn for", val)
        content = content .. generate_detour_fn(val)
    end

    -- content = content .. generate_detour_fn("spawn_small_enemies")
    -- content = content .. generate_detour_fn("spawn_big_enemies")
    -- content = content .. generate_detour_fn("spawn_items")

    ModTextFileSetContent(filename, content)
end

local function patch_file_dummy_detour(filename)
    local content = ModTextFileGetContent(filename)

    for val in string.gmatch(wang_scripts, "ew_detour_(.-),") do
        content = content .. generate_dummy_detour_fn(val)
    end

    ModTextFileSetContent(filename, content)
end

function module.on_late_init()
    -- Get list of all files to hook into
    print("Entangled: discovering biome scripts. Expect some error messages from nxml.")
    local already_found = {}
    local ignore = {
        ["data/scripts/biomes/moon_room.lua"] = true,
        ["data/scripts/biomes/watercave.lua"] = true,
        ["data/scripts/biomes/tower_end.lua"] = true,
    }
    local biomes_to_load = nxml.parse_file("data/biome/_biomes_all.xml")
    for biome in biomes_to_load:each_of("Biome") do
        local biome_filename = biome.attr.biome_filename
        if biome_filename == nil then
            goto continue
        end
        local ok, biome_file = pcall(nxml.parse_file, biome_filename)
        if not ok then
            print("Failed to parse file: " .. biome_filename)
            goto continue
        end
        for topology in biome_file:each_of("Topology") do
            local script = topology.attr.lua_script
            if script ~= nil and not already_found[script] and not ignore[script] then
                -- print("Discovered script", script)
                already_found[script] = true
                table.insert(module.files_with_spawnhooks, script)
            end
        end
        ::continue::
    end
    print("Complete")

    for _, filename in ipairs(module.files_with_spawnhooks) do
        if string.sub(filename, 1, 1) ~= "#" then
            patch_file(filename)
        elseif filename ~= "#" then
            patch_file_dummy_detour(string.sub(filename, 2, -1))
        end
    end
end

-- Runs a wang spawn fn if it wasn't called for these coordinates yet.
local function run_spawn_fn(file, fn, x, y, w, h, is_open_path, wand_allow_shared)
    local args = x .. "," .. y .. "," .. tostring(w or 0) .. "," .. tostring(h or 0) .. "," .. tostring(not not is_open_path)
    local code = "function RegisterSpawnFunction(...) end\n"
        .. "dofile_once(" .. string.format("%q", file) .. ")\n"
    if wand_allow_shared == "world_shop" or wand_allow_shared == "world_shop_replay" then
        if wand_allow_shared == "world_shop_replay" then
            code = code .. "LoadPixelScene = function() end\n"
        end
        code = code
            .. 'dofile_once("mods/quant.ew/files/system/shop_slots/world.lua").spawn('
            .. string.format("%q,%q,", file, fn) .. args .. ")"
    elseif wand_allow_shared == "temple_replay" then
        -- The explorer already placed the true shelves into the synced world.
        -- Recreate the guest's item copies without writing terrain back.
        code = code .. "LoadPixelScene = function() end\n" .. fn .. "(" .. args .. ")"
    elseif wand_allow_shared ~= nil then
        local key = "ew_foxy_world_wand_spot_" .. personal_shops.slot(x, y)
        code = code
            .. 'dofile_once("mods/quant.ew/files/system/world_wands/spawn.lua").run('
            .. fn .. "," .. tostring(wand_allow_shared) .. "," .. string.format("%q", key) .. "," .. args .. ")"
    else
        code = code .. fn .. "(" .. args .. ")"
    end
    util.run_in_new_context(code)
end

local function run_spawn_fn_if_uniq(file, fn, x, y, w, h, is_open_path)
    -- Check if we have been called already.
    -- file shouldn't be significant, as (fn, x, y) seem to be always unique
    async(function()
        local flag = "wspwn_" .. fn .. "_" .. x .. "_" .. y
        if uniq_flags.request_flag(flag) then
            run_spawn_fn(file, fn, x, y, w, h, is_open_path)
        end
    end)
end

local pending_temple_shops = {}
local pending_world_shops = {}
local pending_world_wands = {}

local function is_world_wand_spawn(file, fn)
    -- Keep mod-added callbacks, boss rewards, chests and trap controls on
    -- their stock EW paths. This handles ordinary biome map wand points.
    return fn == "spawn_wands"
        and type(file) == "string"
        and file:match("^data/scripts/biomes/[%w_/]+%.lua$") ~= nil
end

local function run_world_wands(file, fn, x, y, w, h, is_open_path)
    local started = "ew_foxy_world_wand_callback_" .. personal_shops.slot(x, y)
    if GameHasFlagRun(started) then
        return
    end
    GameAddFlagRun(started)
    -- The original table can choose non-wand loot. Only the original
    -- session-wide winner runs those loads, while each player gets wands.
    async(function()
        local flag = "wspwn_" .. fn .. "_" .. x .. "_" .. y
        local allow_shared = uniq_flags.request_flag(flag) == true
        run_spawn_fn(file, fn, x, y, w, h, is_open_path, allow_shared)
    end)
end


local function run_local_temple_shop(file, fn, x, y, w, h, is_open_path, replay)
    if not personal_shops.claim_temple(x, y) then
        return
    end
    local ok, err = pcall(run_spawn_fn, file, fn, x, y, w, h, is_open_path, replay and "temple_replay" or nil)
    if not ok then
        -- Generation yielded an error; do not blindly retry a partial show
        -- within this same scene. Report the original exception.
        error(err)
    end
    if not replay then
        CrossCall("ew_foxy_world_wand_discovered", personal_shops.temple_key(x, y), "temple_shop", x, y)
    end
end

util.add_cross_call("ew_foxy_replay_temple_shop", function(x, y)
    if personal_shops.enabled() then
        run_local_temple_shop("data/scripts/biomes/temple_altar.lua", "spawn_all_shopitems", x, y, 0, 0, false, true)
    end
end)

local function run_local_world_shop(file, fn, x, y, w, h, is_open_path, replay)
    local key = world_shops.callback_key(file, fn, x, y)
    if not key then return end
    if not GameHasFlagRun(key) then
        -- The callback may create several paid slots. Their own stocked/sold flags
        -- prevent re-creation even if a callback or catalogue packet is repeated.
        run_spawn_fn(file, fn, x, y, w, h, is_open_path, replay and "world_shop_replay" or "world_shop")
        GameAddFlagRun(key)
    end
    if not replay then
        CrossCall("ew_foxy_world_wand_discovered", key, "world_shop", x, y, file, fn)
    end
end

util.add_cross_call("ew_foxy_replay_world_shop", function(file, fn, x, y)
    if personal_shops.enabled() and world_shops.matches(file, fn) then
        run_local_world_shop(file, fn, x, y, 0, 0, false, true)
    end
end)

local function dispatch_shared(file, fn, x, y, w, h, is_open_path)
    run_spawn_fn_if_uniq(file, fn, x, y, w, h, is_open_path)

    -- Make so that whatever items get spawned won't be free because they count as "stolen".
    if fn == "spawn_all_shopitems" then
        EntityLoad("data/entities/buildings/shop_hitbox.xml", x, y)
    end
end

util.add_cross_call("ew_wang_detour", function(file, fn, x, y, w, h, is_open_path)
    if not ctx.proxy_opt.pvp and file == "data/scripts/biomes/temple_altar.lua" and fn == "spawn_all_shopitems"
        and (not personal_shops.ready() or personal_shops.enabled()) then
        -- Don't call world generation from inside the biome's own callback.
        pending_temple_shops[personal_shops.slot(x, y)] = { file, fn, x, y, w, h, is_open_path }
        return
    end
    if not ctx.proxy_opt.pvp and is_world_wand_spawn(file, fn)
        and (not personal_shops.ready() or personal_shops.enabled()) then
        pending_world_wands[personal_shops.slot(x, y)] = { file, fn, x, y, w, h, is_open_path }
        return
    end
    if not ctx.proxy_opt.pvp and world_shops.matches(file, fn)
        and (not personal_shops.ready() or personal_shops.enabled()) then
        local key = fn .. "_" .. personal_shops.slot(x, y)
        pending_world_shops[key] = { file, fn, x, y, w, h, is_open_path }
        return
    end
    if world_shops.needs_extra_detour(file, fn) then
        run_spawn_fn(file, fn, x, y, w, h, is_open_path)
        return
    end
    dispatch_shared(file, fn, x, y, w, h, is_open_path)
end)

function module.on_world_update()
    if not personal_shops.ready() then
        return
    end
    for slot, args in pairs(pending_world_wands) do
        pending_world_wands[slot] = nil
        if personal_shops.enabled() then
            run_world_wands(unpack(args, 1, 7))
        else
            dispatch_shared(unpack(args, 1, 7))
        end
    end
    for slot, args in pairs(pending_world_shops) do
        pending_world_shops[slot] = nil
        if personal_shops.enabled() then
            run_local_world_shop(unpack(args, 1, 7))
        elseif world_shops.needs_extra_detour(args[1], args[2]) then
            run_spawn_fn(unpack(args, 1, 7))
        else
            dispatch_shared(unpack(args, 1, 7))
        end
    end
    -- Remove one entry at a time so an isolated failure does not lose the rest.
    for slot, args in pairs(pending_temple_shops) do
        pending_temple_shops[slot] = nil
        if personal_shops.enabled() then
            run_local_temple_shop(unpack(args, 1, 7))
        else
            dispatch_shared(unpack(args, 1, 7))
        end
    end
end

rpc.opts_reliable()
function rpc.sync_pixel_scene(
    materials_filename,
    colors_filename,
    x,
    y,
    background_file,
    skip_biome_checks,
    skip_edge_textures
)
    LoadPixelScene(materials_filename, colors_filename, x, y, background_file, skip_biome_checks, skip_edge_textures)
end

util.add_cross_call("ew_sync_pixel_scene", rpc.sync_pixel_scene)

return module
