local rpc = net.new_rpc_namespace()

local module = {}
local motion = dofile_once("mods/quant.ew/files/core/motion_samples.lua")
local inventory_recovery = dofile_once("mods/quant.ew/files/system/inventory_recovery/inventory_recovery.lua")
local gold_share = dofile_once("mods/quant.ew/files/system/gold_share/receive.lua")

local death_wallet = dofile_once("mods/quant.ew/files/system/gold_share/death_wallet.lua")

local function undc(ent)
    local sprite = EntityGetFirstComponentIncludingDisabled(ent, "SpriteComponent")
    local name = sprite and ComponentGetValue2(sprite, "image_file")
    if type(name)=="string" and name:match("_dc%.xml$") then
        ComponentSetValue2(sprite,"image_file",name:sub(1,-8)..".xml")
    end
    for _, child in ipairs(EntityGetAllChildren(ent) or {}) do
        if EntityGetName(child) == "notcursor" or EntityGetName(child) == "cursor" then
            sprite = EntityGetFirstComponentIncludingDisabled(child, "SpriteComponent")
            if sprite then EntitySetComponentIsEnabled(child, sprite, true) end
        end
    end
    EntityAddTag(ent, "ew_client")
    EntityAddTag(ent, "ew_peer")
end

-- Both fields are int64 in the engine. A heart can send a wallet but no
-- ingestion sample before its polymorph reaches the returning carrier.
-- Missing fields must not clear a valid component or skip the other field.
local function display_int(entity, name, field, value)
    if type(value) ~= "number" or value < -2^63 or value >= 2^63 or value % 1 ~= 0 then return end
    local component = EntityGetFirstComponentIncludingDisabled(entity, name)
    if component and component ~= 0 then ComponentSetValue2(component, field, value) end
end

rpc.opts_snapshot()
function rpc.send_money_and_ingestion(money, _delta, ingestion_size)
    local player = ctx.rpc_player_data
    if not player or player == ctx.my_player then return end
    local entity = player.entity
    if not entity or entity == 0 or not EntityGetIsAlive(entity) then return end
    display_int(entity, "WalletComponent", "money", money)
    display_int(entity, "IngestionComponent", "ingestion_size", ingestion_size)
end

-- Preserve this legacy RPC registration/index for mixed-version clients.
function rpc.request_items(peer_id)
    if ctx.my_id==peer_id then inventory_recovery.announce() end
end

local has_twwe_locally

local function finite(n)
    return type(n) == "number" and n > -3.4e38 and n < 3.4e38
end

local my_team
rpc.opts_player_frame()
function rpc.player_update(input_data, pos_data, phys_info, current_slot, team)
    if pos_data and not (finite(pos_data.x) and finite(pos_data.y)
        and finite(pos_data.vel_x) and finite(pos_data.vel_y)) then
        pos_data = nil
    end
    local peer_id = ctx.rpc_peer_id
    if not peer_id or peer_id == ctx.my_id then return end

    if not player_fns.peer_has_player(peer_id) then
        -- A peer with only input data cannot be spawned until it sends a valid position.
        if not pos_data or type(pos_data.x) ~= "number" or type(pos_data.y) ~= "number" then return end
        player_fns.spawn_player_for(peer_id, pos_data.x, pos_data.y, team)
    end
    local player_data = player_fns.peer_get_player_data(peer_id)
    -- A stale roster entry must never steer the real local body.
    if not player_data or player_data == ctx.my_player
        or (ctx.my_player and player_data.entity == ctx.my_player.entity) then return end
    if player_data.dc then
        motion.rejoined(player_data)
        player_data.dc = false
        if not player_data.dc_no_visual then undc(player_data.entity) end
        player_data.dc_no_visual=false
        inventory_recovery.request_peer(peer_id)
        -- The no-visual dead representation is still valid; continue this
        -- packet so its current position and inventory catch up immediately.
    end

    if
        team ~= nil and ctx.proxy_opt.friendly_fire
        and not GameHasFlagRun("ending_game_completed")
        and not EntityHasTag(player_data.entity, "polymorphed")
    then
        local now = GameGetFrameNum()
        if player_data.foxy_team ~= team or player_data.foxy_team_entity ~= player_data.entity
            or now >= (player_data.foxy_team_due or 0) then
            local local_team = my_team or tonumber(ModSettingGet("quant.ew.team")) or 0
            if local_team ~= -1 and team ~= -1 and (team == 0 or local_team == 0 or team ~= local_team) then
                GenomeSetHerdId(player_data.entity, "player_pvp")
            else
                GenomeSetHerdId(player_data.entity, "player")
            end
            player_data.foxy_team, player_data.foxy_team_entity = team, player_data.entity
            player_data.foxy_team_due = now + 10
        end
    end

    if input_data ~= nil then
        player_fns.deserialize_inputs(input_data, player_data)
    end
    if pos_data ~= nil then
        local received_at = GameGetRealWorldTimeSinceStarted and GameGetRealWorldTimeSinceStarted()
        if received_at then motion.position(player_data, pos_data, received_at) end
        player_fns.deserialize_position(pos_data, phys_info, player_data, received_at)
    end
    if current_slot ~= nil then
        if not player_fns.set_current_slot(current_slot,player_data) then
            inventory_recovery.missing_slot(peer_id,current_slot)
        else inventory_recovery.slot_ok(peer_id) end
    else inventory_recovery.slot_ok(peer_id) end
end

function rpc.check_gamemode(gamemode, seed, world_num, has_won)
    local mn = np.GetGameModeNr()
    local gm = np.GetGameModeName(mn)
    if gamemode == "save_slots_enabler" then
        gamemode = ""
    end
    if gamemode == "" then
        gamemode = "new run"
    end
    if gm == "save_slots_enabler" then
        gm = ""
    end
    if gm == "" then
        gm = "new run"
    end
    local same_mode = gamemode == gm
    local my_seed = StatsGetValue("world_seed")

    if not same_mode then
        GamePrint("Player: " .. ctx.rpc_player_data.name .. ", is on a different gamemode number then you")
        GamePrint("their game mode: " .. gamemode)
        GamePrint("your game mode: " .. gm)
    end
    local mine, theirs = tonumber(my_seed), tonumber(seed)
    if mine and theirs and mine ~= theirs and mine > 0 and theirs > 0 then
        if ctx.proxy_opt.seed_guard_v1 and not ctx.is_host and ctx.rpc_peer_id == ctx.host_id then
            GamePrint("EW: получен фактический сид хоста. Перезапустите Noita из того же лобби.")
            net.proxy_send("seed_guard_mismatch", string.format("%.0f %.0f", mine, theirs))
            return
        end
        GamePrint("Player: " .. ctx.rpc_player_data.name .. ", is on a different seed then you")
        GamePrint("their seed: " .. seed)
        GamePrint("your seed: " .. my_seed)
        return -- Do not accept ending flags from a different world.
    end
    if world_num ~= ctx.proxy_opt.world_num then
        GamePrint("Player: " .. ctx.rpc_player_data.name .. ", is on a different world number then you")
        GamePrint("their num: " .. world_num)
        GamePrint("your num: " .. ctx.proxy_opt.world_num)
        GamePrint("world sync stops from this")
        return
    end
    if has_won == true and same_mode and mine and mine > 0 and mine == theirs
        and not GameHasFlagRun("ending_game_completed") then
        GameAddFlagRun("ending_game_completed")
        GameAddFlagRun("ew_fight_started")
    end
end

local frame_rate = dofile_once("mods/quant.ew/files/core/frame_rate.lua")
local sample_rate = frame_rate.new()

rpc.opts_snapshot()
function rpc.update_fps(fps)
    if not ctx.rpc_player_data or not frame_rate.valid(fps) then return end
    ewext.set_player_fps(ctx.rpc_peer_id, fps)
    ctx.rpc_player_data.fps = fps
    if GameGetRealWorldTimeSinceStarted then
        ctx.rpc_player_data.foxy_diag_fps_at = GameGetRealWorldTimeSinceStarted()
    end
end

local first = true

local find_later = false

local twwe_x

local twwe_y

function module.on_peer_welcome(peer_id)
    gold_share.welcome(peer_id)
end

function module.on_world_initialized()
    motion.reset()
    inventory_recovery.reset()
    gold_share.initialize()
end

function module.on_world_update_post()
    player_fns.restore_grounded_positions()
end

function module.on_world_update()
    inventory_recovery.tick()
    gold_share.tick()
    if first then
        local mn = np.GetGameModeNr()
        local gm = np.GetGameModeName(mn)
        net.send("join_notify", { ctx.my_player.name, gm }, true)
        first = false
    end
    local input_data = player_fns.serialize_inputs(ctx.my_player)
    local pos_data, phys_info = player_fns.serialize_position(ctx.my_player)
    local current_slot = player_fns.get_current_slot(ctx.my_player)
    if input_data ~= nil or pos_data ~= nil then
        if not ctx.proxy_opt.friendly_fire then
            my_team = nil
        elseif my_team == nil or GameGetFrameNum() % 10 == 7 then
            my_team = tonumber(ModSettingGet("quant.ew.team")) or 0
        end

        rpc.player_update(input_data, pos_data, phys_info, current_slot, my_team)
        if GameGetFrameNum() % 300 == 53 then
            local n = np.GetGameModeNr()
            rpc.check_gamemode(
                np.GetGameModeName(n),
                StatsGetValue("world_seed"),
                ctx.proxy_opt.world_num,
                GameHasFlagRun("ending_game_completed")
            )
        end
    end

    if GameGetFrameNum() % 32 == 7 then
        local mx, my = GameGetCameraPos()
        for peer_id, player in pairs(ctx.players) do
            local ent = player.entity
            local children = EntityGetAllChildren(ent) or {}
            if ctx.my_id ~= peer_id then
                for _, child in ipairs(children) do
                    if EntityGetName(child) == "cursor" then
                        if ModSettingGet("quant.ew.disable_cursors") then
                            local sprite = EntityGetFirstComponent(child, "SpriteComponent")
                            if sprite ~= nil and sprite ~= 0 then
                                EntitySetComponentIsEnabled(child, sprite, false)
                            end
                        elseif not player.dc then
                            EntitySetComponentIsEnabled(
                                child,
                                EntityGetFirstComponentIncludingDisabled(child, "SpriteComponent"),
                                true
                            )
                        end
                    end
                    if EntityGetName(child) == "notcursor" then
                        EntitySetComponentIsEnabled(
                            child,
                            EntityGetFirstComponentIncludingDisabled(child, "SpriteComponent"),
                            true
                        )
                    end
                end
            end
            local x, y = EntityGetTransform(ent)
            local notplayer = EntityHasTag(ent, "ew_notplayer")
                and not ctx.proxy_opt.perma_death
                and (not ctx.proxy_opt.no_notplayer or EntityHasTag(ent,"ew_foxy_timeout_ghost"))
            if notplayer and GameHasFlagRun("ending_game_completed") then
                goto continue
            end
            if x == nil or not EntityGetIsAlive(ent) or (not notplayer and EntityHasTag(ent, "polymorphed")) then
                goto continue
            end
            local dx, dy = x - mx, y - my
            local custom_cape = not notplayer and ctx.foxy_skin_cape and ctx.foxy_skin_cape[peer_id]
            local cape
            for _, child in ipairs(children) do
                if not custom_cape and EntityGetName(child) == "cape" then
                    local cpe = EntityGetFirstComponentIncludingDisabled(child, "VerletPhysicsComponent")
                    local cx, cy = x, y
                    if cpe then cx, cy = ComponentGetValue2(cpe, "m_position_previous") end
                    local dcx, dcy = mx - cx, my - cy
                    if dcx * dcx + dcy * dcy > 350 * 350 then
                        EntityKill(child)
                    else
                        cape = child
                    end
                    break
                end
            end
            local light = EntityGetFirstComponentIncludingDisabled(ent, "LightComponent")
            if dx * dx + dy * dy > 350 * 350 then
                if cape ~= nil then
                    EntityKill(cape)
                end
                if light ~= nil then
                    EntitySetComponentIsEnabled(ent, light, false)
                end
            else
                if light ~= nil then
                    EntitySetComponentIsEnabled(ent, light, true)
                end
                if cape == nil and not custom_cape then
                    local player_cape_sprite_file
                    if notplayer then
                        player_cape_sprite_file = "mods/quant.ew/files/system/local_health/notplayer/notplayer_cape.xml"
                    else
                        player_cape_sprite_file = "mods/quant.ew/files/system/player/tmp/" .. peer_id .. "_cape.xml"
                    end
                    local cape2 = EntityLoad(player_cape_sprite_file, x, y)
                    EntityAddChild(ent, cape2)
                end
            end
            ::continue::
        end
    end

    local update_wallet, publish_wallet = gold_share.wallet_tick(GameGetFrameNum())
    if update_wallet then
        local ingestion = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "IngestionComponent")
        local send,last_money=death_wallet.sync(ctx.my_player.entity,ctx.my_player.currently_polymorphed,ingestion,gold_share.apply)
        if send and publish_wallet then
            rpc.send_money_and_ingestion(
                last_money,
                0, -- Retain the upstream RPC layout. Never share wallet deltas.
                ingestion and ComponentGetValue2(ingestion, "ingestion_size")
            )
        end
    end

    local frame, now = GameGetFrameNum(), GameGetRealWorldTimeSinceStarted()
    if pos_data then motion.position(ctx.my_player, pos_data, now) end
    motion.tick(now, frame)
    if frame % 4 == 3 then
        local fps = sample_rate(frame, now)
        if fps then
            ctx.my_player.fps = fps
            ewext.set_player_fps(ctx.my_id, fps)
            rpc.update_fps(fps)
        end
    end

    if GameGetFrameNum() % 19 == 7 then
        local entity = ctx.my_player and ctx.my_player.entity
        -- A death/heart transition can leave an entity handle with no live body.
        -- Do not clear the persistent cleanup flag until a valid body is back.
        if not entity or entity == 0 or not EntityGetIsAlive(entity) then
            return
        end
        local x, y = EntityGetTransform(entity)
        if type(x) ~= "number" or type(y) ~= "number" then
            return
        end
        if not EntityHasTag(entity, "polymorphed_player") and not EntityHasTag(entity, "heart_statue")
            and not EntityHasTag(entity, "ew_notplayer") then
            if find_later or (HasFlagPersistent("ew_twwe") and has_twwe_locally == nil) then
                find_later = false
                RemoveFlagPersistent("ew_twwe")
                for _, ent in ipairs(EntityGetAllChildren(entity) or {}) do
                    local com = EntityGetFirstComponentIncludingDisabled(ent, "GameEffectComponent")
                    if
                        com ~= nil and com ~= 0
                        and ComponentGetValue2(com, "effect") == "EDIT_WANDS_EVERYWHERE"
                        and not EntityHasTag(ent, "perk_entity")
                    then
                        RemoveFlagPersistent("ew_twwe")
                        EntityKill(ent)
                        break
                    end
                end
            end
            if not ctx.my_player.twwe then
                local found = false
                for _, data in pairs(ctx.players) do
                    if data.twwe and data.entity and data.entity ~= 0 and EntityGetIsAlive(data.entity) then
                        local tx, ty = EntityGetTransform(data.entity)
                        if type(tx) == "number" and type(ty) == "number" then
                            local dx, dy = tx - x, ty - y
                            if dx * dx + dy * dy < 20 * 20 then
                                found = true
                                break
                            end
                        end
                    end
                end
                if found then
                    twwe_x, twwe_y = x, y
                    if has_twwe_locally == nil then
                        AddFlagPersistent("ew_twwe")
                        has_twwe_locally = EntityLoad("mods/quant.ew/files/system/player/twwe.xml", twwe_x, twwe_y)
                        if has_twwe_locally and has_twwe_locally ~= 0 then
                            EntityAddChild(entity, has_twwe_locally)
                        else
                            has_twwe_locally = nil
                            RemoveFlagPersistent("ew_twwe")
                        end
                    end
                elseif has_twwe_locally ~= nil and (math.abs(twwe_x - x) >= 8 or math.abs(twwe_y - y) >= 8) then
                    RemoveFlagPersistent("ew_twwe")
                    EntityKill(has_twwe_locally)
                    has_twwe_locally = nil
                    twwe_x, twwe_y = nil, nil
                end
            elseif has_twwe_locally ~= nil and (math.abs(twwe_x - x) >= 8 or math.abs(twwe_y - y) >= 8) then
                RemoveFlagPersistent("ew_twwe")
                EntityKill(has_twwe_locally)
                has_twwe_locally = nil
                twwe_x, twwe_y = nil, nil
            end
        elseif has_twwe_locally ~= nil or HasFlagPersistent("ew_twwe") then
            find_later = true
            has_twwe_locally = nil
            twwe_x, twwe_y = nil, nil
        end
    end
end

return module
