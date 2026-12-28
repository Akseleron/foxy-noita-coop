local function lazyload()
    dofile_once("data/scripts/perks/perk_list.lua")
end

local perk_fns = {}
local replicas = dofile_once("mods/quant.ew/files/core/perk_sync.lua")

local rules = dofile_once("mods/quant.ew/files/core/perk_rules.lua")
local perks_to_ignore, global_perks

local function configure()
    if global_perks then return end
    local extras = {}
    for _, file in ipairs(ModLuaFileGetAppends("mods/quant.ew/files/api/global_perks.lua") or {}) do
        local ids = dofile(file)
        if type(ids) == "table" then
            for _, id in ipairs(ids) do extras[#extras+1] = id end
        end
    end
    perks_to_ignore, global_perks = rules.configure(ctx.proxy_opt.disabled_globals, extras)
end

local function set_lukki(entity, peer_id)
    for _, child in ipairs(EntityGetAllChildren(entity) or {}) do
        for _, sprite in ipairs(EntityGetComponent(child, "SpriteComponent") or {}) do
            local img = ComponentGetValue(sprite, "image_file")
            local new
            if EntityHasTag(entity, "ew_notplayer") then
                if img == "data/entities/misc/perks/attack_foot/limb_a.png" then
                    new = "mods/quant.ew/files/system/local_health/notplayer/limb_a.png"
                elseif img == "data/entities/misc/perks/attack_foot/limb_B.png" then
                    new = "mods/quant.ew/files/system/local_health/notplayer/limb_b.png"
                elseif img == "data/entities/misc/perks/attack_foot/knee.png" then
                    new = "mods/quant.ew/files/system/local_health/notplayer/knee.png"
                end
            else
                if img == "data/entities/misc/perks/attack_foot/limb_a.png" then
                    new = "mods/quant.ew/files/system/player/tmp/" .. peer_id .. "_limb_a.png"
                elseif img == "data/entities/misc/perks/attack_foot/limb_B.png" then
                    new = "mods/quant.ew/files/system/player/tmp/" .. peer_id .. "_limb_b.png"
                elseif img == "data/entities/misc/perks/attack_foot/knee.png" then
                    new = "mods/quant.ew/files/system/player/tmp/" .. peer_id .. "_knee.png"
                end
            end
            if new ~= nil then
                ComponentSetValue(sprite, "image_file", new)
            end
        end
    end
end

function perk_fns.get_my_perks()
    lazyload()
    local perks = {}
    local got_twwe
    for i = 1, #perk_list do
        local perk_id = perk_list[i].id
        local perk_flag_name = get_perk_picked_flag_name(perk_id)
        local perk_count = tonumber(GlobalsGetValue(perk_flag_name .. "_PICKUP_COUNT", "0"))
        if perk_count and perk_count > 0 and perk_count % 1 == 0 then
            perks[perk_id] = perk_count
            if perk_id == "ATTACK_FOOT" then
                set_lukki(ctx.my_player.entity, ctx.my_id)
            elseif perk_id == "EDIT_WANDS_EVERYWHERE" then
                got_twwe = true
            end
        end
    end
    ctx.my_player.twwe = got_twwe
    return perks
end

local last_sent
local function changed(perks)
    if not last_sent then return true end
    for id, count in pairs(perks) do if last_sent[id] ~= count then return true end end
    for id in pairs(last_sent) do if not perks[id] then return true end end
    return false
end

function perk_fns.publish(joined)
    local frame = GameGetFrameNum()
    if not joined and frame % 15 ~= 10 then return end
    local reset = GlobalsGetValue("ew_foxy_refresh_perks", "0") == "1"
    if not joined and not reset and frame % 120 ~= 10 then return end
    local perks = perk_fns.get_my_perks()
    -- A reliable full list replaces the previous one. Repeat for a new
    -- peer or a slow join, not every time we sample the local flags.
    if joined or reset or frame % 600 == 10 or changed(perks) then
        net.send_player_perks(perks)
        last_sent = perks
    end
    if reset then GlobalsSetValue("ew_foxy_refresh_perks", "0") end
end

local function current_count(id)
    return tonumber(GlobalsGetValue(get_perk_picked_flag_name(id) .. "_PICKUP_COUNT", "0")) or 0
end

local function spawn_perk(id)
    lazyload()
    if not get_perk_with_id(perk_list, id) then return false end
    local player = ctx.my_player.entity
    local x, y = EntityGetTransform(player)
    if x == nil then return false end
    local item = perk_spawn(x, y - 8, id)
    if not item or item == 0 then return false end
    perk_pickup(item, player, nil, true, false)
    return true
end

local function mark_child(child, children)
    if not child or child == 0 then return end
    EntityAddTag(child, "perk_entity")
    if children then children[child] = true end
end

local function give_one_perk(entity_who_picked, perk_info, count, allow_globals, peer_id, children)
    lazyload()

    if perk_info.ui_icon ~= nil then
        local icon = EntityCreateNew()
        mark_child(icon, children)
        EntityAddComponent2(
            icon,
            "UIIconComponent",
            { icon_sprite_file = perk_info.ui_icon, name = perk_info.ui_name, description = perk_info.ui_description }
        )
        EntityAddChild(entity_who_picked, icon)
    end

    if not perks_to_ignore[perk_info.id] or (allow_globals and global_perks[perk_info.id]) then
        -- add game effect
        if perk_info.game_effect ~= nil then
            local game_effect_comp, ent = replicas.effect(entity_who_picked, perk_info.game_effect)
            if game_effect_comp ~= nil then
                ComponentSetValue(game_effect_comp, "frames", "-1")
                mark_child(ent, children)
            end
        end

        if perk_info.game_effect2 ~= nil then
            local game_effect_comp, ent = replicas.effect(entity_who_picked, perk_info.game_effect2)
            if game_effect_comp ~= nil then
                ComponentSetValue(game_effect_comp, "frames", "-1")
                mark_child(ent, children)
            end
        end

        if perk_info.func ~= nil then
            perk_info.func(0, entity_who_picked, "", count)
            if perk_info.id == "ATTACK_FOOT" and peer_id ~= nil then
                set_lukki(entity_who_picked, peer_id)
            end
        end

        local no_remove = perk_info.do_not_remove or false

        -- particle effect only applied once
        if perk_info.particle_effect ~= nil and (count <= 1) then
            local particle_id = EntityLoad("data/entities/particles/perks/" .. perk_info.particle_effect .. ".xml")

            if no_remove == false then
                mark_child(particle_id, children)
            end

            EntityAddChild(entity_who_picked, particle_id)
        end
    end
    if perk_info.id == "TELEKINESIS" then
        local tele = EntityGetFirstComponent(entity_who_picked, "TelekinesisComponent")
        if tele ~= nil then
            ComponentSetValue2(tele, "kick_to_use", false)
        end
    end
    if perk_info.id == "EDIT_WANDS_EVERYWHERE" then
        return true
    end
end

local api = {}

function api.resolve(id)
    lazyload()
    return get_perk_with_id(perk_list, id)
end

function api.scripted(id)
    local info = api.resolve(id)
    return not info or (info.func ~= nil and not perks_to_ignore[id])
        or info.do_not_remove or id == "TELEKINESIS"
end

function api.grant(player, info, count, children)
    give_one_perk(player.entity, info, count, false, player.peer_id, children)
end

function perk_fns.update_perks(perk_data, player_data)
    if not replicas.receive(player_data, perk_data) then return end
    configure()
    local state = player_data.perk_sharing or {}
    rules.observe(state, perk_data, global_perks)
    player_data.perk_sharing = state
    replicas.apply(player_data, api)
end

function perk_fns.update_perks_for_entity(perk_data, entity, allow_perk)
    lazyload()
    configure()
    local current_counts = util.get_ent_variable(entity, "ew_current_perks") or {}
    for perk_id, count in pairs(perk_data) do
        local current = (current_counts[perk_id] or 0)
        local diff = count - current
        if diff ~= 0 then
            local perk_info = get_perk_with_id(perk_list, perk_id)
            if perk_info == nil then
                print("Unknown perk id: " .. perk_id)
                goto continue
            end
            if diff > 0 then
                if allow_perk(perk_info.id) then
                    for i = current + 1, count do
                        give_one_perk(entity, perk_info, i, true)
                    end
                end
            end
        end
        ::continue::
    end

    -- This is NOT done here
    -- util.set_ent_variable(entity, "ew_current_perks", perk_data)
end

local function ready_for_pickup()
    local me = ctx.my_player
    local e = me and me.entity
    return e and e ~= 0 and EntityGetIsAlive(e) and not me.currently_polymorphed
        and not EntityHasTag(e, "ew_notplayer") and not EntityHasTag(e, "heart_statue")
        and not EntityHasTag(e, "polymorphed_player") and not GameHasFlagRun("ew_flag_notplayer_active")
        and not ctx.run_ended and not ctx.proxy_opt.foxy_recovering
end

function perk_fns.on_world_update()
    local tick = GameGetFrameNum() % 15 == 11
    local reset = tick and GlobalsGetValue("ew_foxy_altar_reset", "0") == "1"
    if reset then GlobalsSetValue("ew_foxy_altar_reset", "0") end
    local budget = 4
    for id, player in pairs(ctx.players) do
        if id ~= ctx.my_id then
            replicas.apply(player, api)
            local state = player.perk_sharing
            if tick and state and state.pending then
                if reset then
                    state.pending = nil
                elseif budget > 0 and not player.dc and ready_for_pickup() then
                    budget = rules.deliver(state, budget, current_count, spawn_perk)
                end
            end
        end
    end
end

return perk_fns
