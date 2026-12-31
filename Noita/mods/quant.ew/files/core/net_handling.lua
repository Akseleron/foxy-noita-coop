local statue_transport = dofile_once("mods/quant.ew/files/system/heart_statue/transport.lua")
local perk_fns = dofile_once("mods/quant.ew/files/core/perk_fns.lua")

local net_handling = {
    proxy = {},
    mod = {},
    pending_requests = {},
}

function net_handling.proxy.seed(_, value)
    local seed = tonumber(value)
    if seed == 0 then
        seed = 1
    end
    if seed ~= nil then
        SetWorldSeed(seed)
        SetRandomSeed(seed, 141)
    end
end

function net_handling.proxy.normal_flag(_, flag, new)
    if ctx.biome_pending then return end
    local coro = net_handling.pending_requests[flag]
    if coro ~= nil then
        net_handling.pending_requests[flag] = nil
        if type(coro) == "function" then
            coro(new == "true")
        else
            local ok, err = coroutine.resume(coro, new == "true")
            if not ok then print("EW flag callback failed: " .. tostring(err)) end
        end
    end
end

function net_handling.proxy.slow_flag(_, ent, new)
    if ctx.biome_pending then return end
    ent = tonumber(ent)
    if new == "true" then
        if EntityGetIsAlive(ent) then
            ewext.track(ent)
        end
    else
        EntityKill(ent)
    end
end

function net_handling.proxy.moon_flag(_, x, yb)
    if ctx.biome_pending then return end
    x = tonumber(x)
    local y = tonumber(string.sub(yb, 1, -2))
    local b = string.sub(yb, -1) == "1"
    if b then
        EntityLoad("data/entities/items/pickup/sun/newsun_dark.xml", x, y)
    else
        EntityLoad("data/entities/items/pickup/sun/newsun.xml", x, y)
    end
end

function net_handling.proxy.stevari_flag(_, x, yb)
    if ctx.biome_pending then return end
    if GlobalsGetValue("TEMPLE_PEACE_WITH_GODS") == "1" or ctx.proxy_opt.pvp then
        return
    end
    x = tonumber(x)
    local y = tonumber(string.sub(yb, 1, -2))
    local b = string.sub(yb, -1) == "1"

    local guard_spawn_id = EntityGetClosestWithTag(x, y, "guardian_spawn_pos")
    local guard_x = x
    local guard_y = y

    if guard_spawn_id ~= 0 then
        guard_x, guard_y = EntityGetTransform(guard_spawn_id)
        if b then
            EntityKill(guard_spawn_id)
        end
    end

    if b then
        EntityLoad("data/entities/misc/spawn_necromancer_shop.xml", guard_x, guard_y)
    else
        EntityLoad("mods/quant.ew/files/system/stevari/spawn_necromancer_shop.xml", guard_x, guard_y)
    end
end

function net_handling.proxy.peer_id(_, value)
    print("My peer_id: " .. value)
    ctx.my_id = value
    ctx.is_host = ctx.my_id == ctx.host_id
end

-- Local proxy frame only. Keep the name separate from the space-delimited
-- options and do not spawn a player, infer liveness or run code on receipt.
net_handling.proxy[4] = function(_, body)
    if ctx.run_ended or type(body) ~= "string" or #body <= 16 or #body > 144 then return end
    local id = body:sub(1, 16)
    if id == ctx.my_id or not id:match("^[0-9a-f]+$") then return end
    local player = ctx.players[id]
    if player then
        ctx.hook.on_peer_label(id, player, body:sub(17))
    else
        ctx.pending_labels[id] = body:sub(17)
    end
end

-- A direct peer may finish the host-approved handshake after our initial
-- broadcast. Exchange fresh inventories and perks only with an admitted ID.
function net_handling.proxy.join(_, id)
    -- Proxy admissions precede ctx.ready. Never infer a death from an absent replica.
    if not id or id == ctx.my_id or ctx.run_ended then return end
    ctx.foxy_party_members = ctx.foxy_party_members or {}
    ctx.foxy_party_members[id] = true
    ctx.foxy_party_revision = (ctx.foxy_party_revision or 0) + 1
    if ctx.ready and not ctx.run_ended and id ~= ctx.my_id then
        net.send_to_peer(id, "welcome", nil, true)
    end
end

function net_handling.proxy.debug(_, value)
    ctx.debug = value == "true"
end

function net_handling.proxy.host_id(_, value)
    ctx.host_id = value
    ctx.is_host = ctx.my_id == ctx.host_id
end

function net_handling.proxy.proxy_opt(_, key, value)
    --print("Proxy opt [str]: " .. key .. " = " .. tostring(value))
    ctx.proxy_opt[key] = value
    if key == "name" and ctx.my_player and ctx.hook and ctx.hook.on_local_name_changed then
        ctx.hook.on_local_name_changed()
    end
end

function net_handling.proxy.proxy_opt_num(_, key, value)
    ctx.proxy_opt[key] = tonumber(value)
end

function net_handling.proxy.proxy_opt_bool(_, key, value)
    --print("Proxy opt [bool]: " .. key .. " = " .. value)
    ctx.proxy_opt[key] = value == "true"
end

-- Only the buttons applied by player_fns.deserialize_inputs. A final
-- down edge can be queued for the next frame even after down is cleared.
local remote_buttons = {
    "Kick", "Fire", "Fire2", "Action", "Left", "Right", "Up", "Down",
    "Jump", "Fly", "LeftClick", "RightClick",
}
local function clear_remote_input(entity)
    local c = EntityGetFirstComponentIncludingDisabled(entity, "ControlsComponent")
    if not c or c == 0 then return end
    local frame = GameGetFrameNum()
    for _, name in ipairs(remote_buttons) do
        ComponentSetValue2(c, "mButtonDown"..name, false)
        local field = "mButtonFrame"..name
        local edge = ComponentGetValue2(c, field)
        if type(edge) == "number" and edge >= frame then ComponentSetValue2(c, field, frame - 2) end
    end
end

function net_handling.proxy.dc(_, peer_id)
    if not peer_id or peer_id == ctx.my_id then return end
    ctx.foxy_party_revision = (ctx.foxy_party_revision or 0) + 1
    -- Only arm while mod messages are being dispatched. OnPlayerSpawned
    -- sends an ordered welcome; plain transport suspension never sends dc.
    if ctx.ready and not ctx.run_ended then
        ctx.foxy_await_welcome = ctx.foxy_await_welcome or {}
        ctx.foxy_await_welcome[peer_id] = true
    end
    if ctx.foxy_skin_reset then ctx.foxy_skin_reset(peer_id) end
    local player = ctx.players[peer_id]
    if not player or player == ctx.my_player
        or (ctx.my_player and player.entity == ctx.my_player.entity) then return end
    player.controls = nil
    if not player.entity or player.entity==0 or not EntityGetIsAlive(player.entity) then return end
    clear_remote_input(player.entity)
    statue_transport.drop_carried(player.entity,peer_id)
    -- A dead peer still needs the disconnect flag, so its previous shields
    -- and heart marker cannot remain active. Dead representations have no
    -- guaranteed disconnected sprite; don't alter the file name.
    if EntityHasTag(player.entity,"ew_notplayer") and (ctx.proxy_opt.no_notplayer or ctx.proxy_opt.perma_death) then
        player.dc=true
        player.dc_no_visual=true
        ctx.hook.on_peer_game_closed(peer_id)
        return
    end
    player.dc_no_visual=false
    local sprite = EntityGetFirstComponentIncludingDisabled(player.entity, "SpriteComponent")
    local name = sprite and ComponentGetValue2(sprite, "image_file")
    if type(name)=="string" and name:match("%.xml$") and not name:match("_dc%.xml$") then
        ComponentSetValue2(sprite, "image_file", name:sub(1,-5).."_dc.xml")
    end
    for _, child in ipairs(EntityGetAllChildren(player.entity) or {}) do
        if EntityGetName(child) == "notcursor" or EntityGetName(child) == "cursor" then
            sprite = EntityGetFirstComponentIncludingDisabled(child, "SpriteComponent")
            if sprite then EntitySetComponentIsEnabled(child, sprite, false) end
        end
    end
    ctx.players[peer_id].dc = true
    EntityRemoveTag(player.entity, "ew_client")
    EntityRemoveTag(player.entity, "ew_peer")
end

function net_handling.proxy.leave(_, peer_id)
    if not peer_id or peer_id == ctx.my_id then return end
    ctx.foxy_party_revision = (ctx.foxy_party_revision or 0) + 1
    if ctx.foxy_party_members then ctx.foxy_party_members[peer_id] = nil end
    if ctx.pending_labels then ctx.pending_labels[peer_id] = nil end
    if ctx.foxy_await_welcome then ctx.foxy_await_welcome[peer_id] = nil end
    ctx.hook.on_peer_leave(peer_id)
    if ctx.foxy_skin_reset then ctx.foxy_skin_reset(peer_id) end
    local player = ctx.players[peer_id]
    -- During a remap the retired slot can alias the current local body.
    -- Retire that key only. Never drop a carried heart or kill the owner.
    if player and ctx.my_player and (player == ctx.my_player or
        (player.entity and player.entity ~= 0 and player.entity == ctx.my_player.entity)) then
        ctx.players[peer_id] = nil
        return
    end
    if player ~= nil then
        GamePrint("Player " .. player.name .. " left")
        local entity = player.entity
        if entity and entity ~= 0 then
            if EntityGetIsAlive(entity) then
                statue_transport.drop_carried(entity,peer_id)
                EntityKill(entity)
            end
            if ctx.player_data_by_local_entity[entity] == player then ctx.player_data_by_local_entity[entity] = nil end
        end
        ctx.players[peer_id] = nil
    else
        GamePrint("Player " .. peer_id .. " left")
    end
end

function net_handling.mod.inventory(peer_id, inventory_state)
    -- Module is loaded through player_sync, after net itself is initialized.
    -- This handler only updates remote replicas; matching local owner is rejected.
    local recovery=dofile_once("mods/quant.ew/files/system/inventory_recovery/inventory_recovery.lua")
    recovery.normal_received(peer_id,inventory_state)
end

function net_handling.mod.perks(peer_id, perk_data)
    if not ctx.my_player or peer_id == ctx.my_id or not player_fns.peer_has_player(peer_id) then return end
    -- A body can be missing briefly during polymorph. Retain the latest
    -- complete map on the admitted player and apply it to the next body.
    perk_fns.update_perks(perk_data, player_fns.peer_get_player_data(peer_id, true))
end

local function reset_cast_state_if_has_any_other_item(player_data, held)
    for _, item in ipairs(inventory_helper.get_inventory_items(player_data, "inventory_quick") or {}) do
        if item ~= held then
            np.SetActiveHeldEntity(player_data.entity, item)
            np.SetActiveHeldEntity(player_data.entity, held)
            break
        end
    end
end

-- UseItem samples the wand's barrel hotspot independently of its x/y
-- arguments. A deferred cast must not originate from the newest hand pose.
-- Reverse make_fire_data's offset only for this call. Never move a player,
-- a dropped wand, a card in hand, or a projectile with its own offset.
local function aim_cast(entity, item, m)
    local dx, dy = m.target_x - m.x, m.target_y - m.y
    local length = math.sqrt(dx * dx + dy * dy)
    if length < 0.0001 or EntityGetRootEntity(item) ~= entity then return end
    local x, y, angle, sx, sy = EntityGetTransform(item)
    local ox, oy = m.x - dx * 2 / length, m.y - dy * 2 / length + 1
    local direction = math.atan2(dy, dx)
    if math.abs(x - ox) + math.abs(y - oy) < 0.02 and math.abs(angle - direction) < 0.001 then return end
    EntitySetTransform(item, ox, oy, direction, sx, sy)
    return x, y, angle, sx, sy
end

function net_handling.mod.fire(peer_id, fire_data)
    if type(fire_data) ~= "table" or type(fire_data[1]) ~= "table"
        or not player_fns.valid_cast(fire_data[2]) or peer_id == ctx.my_id then return end
    -- Lookup may spawn a replica. A closed game has no authority to cast.
    -- A valid welcome permits an ordered cast before the next motion packet.
    if ctx.foxy_await_welcome and ctx.foxy_await_welcome[peer_id] then return end
    local player_data = player_fns.peer_get_player_data(peer_id)
    local entity = player_data and player_data.entity
    if not entity or entity == 0 or not EntityGetIsAlive(entity) then return end
    if ctx.my_player and (player_data == ctx.my_player or entity == ctx.my_player.entity) then return end
    local controls = EntityGetFirstComponentIncludingDisabled(entity, "ControlsComponent")
    if not controls or controls == 0 then return end
    local message = fire_data[2]
    local held
    if message.flags % 2 == 1 then
        local slot = { message.flags % 4 == 3, message.slot_x, message.slot_y }
        local found, item = player_fns.set_current_slot(slot, player_data)
        if not found then
            -- Do not discharge a different wand on a stale replica.
            local recovery = dofile_once("mods/quant.ew/files/system/inventory_recovery/inventory_recovery.lua")
            if recovery.missing_slot(peer_id, slot) then
                print("EW: missing cast slot, requesting inventory from " .. tostring(peer_id))
            end
            return
        end
        held = item
    else
        held = player_fns.get_active_held_item(entity)
    end
    if not held or held == 0 or not EntityGetIsAlive(held) then return end
    local ability = EntityGetFirstComponentIncludingDisabled(held, "AbilityComponent")
    if not EntityHasTag(held, "card_action") and not (ability and ability ~= 0
        and ComponentGetValue2(ability, "use_gun_script")) then return end
    if message.flags >= 4 then reset_cast_state_if_has_any_other_item(player_data, held) end
    GlobalsSetValue("ew_shooter_rng_" .. tostring(peer_id), tostring(message.special_seed))
    GlobalsSetValue("ew_action_rng_" .. tostring(peer_id), tostring(message.player_action_rng))
    player_data.projectile_rng_init = fire_data[1]
    player_data.projectile_rng_next = 1
    local firing = ComponentGetValue2(controls, "mButtonDownFire")
    if ability and ability ~= 0 and message.mana ~= -1 then
        ComponentSetValue2(ability, "mana", message.mana)
    end
    local old_x, old_y, old_angle, old_sx, old_sy
    if ability and ability ~= 0 and not EntityHasTag(held, "card_action") then
        old_x, old_y, old_angle, old_sx, old_sy = aim_cast(entity, held, message)
    end
    ComponentSetValue2(controls, "mButtonDownFire", false)
    util.set_ent_firing_blocked(entity, false)
    local tagged = EntityHasTag(entity, "player_unit")
    if not tagged then EntityAddTag(entity, "player_unit") end
    -- A spell hook can throw. The replica must still be locked afterwards.
    player_data.foxy_casts = (player_data.foxy_casts or 0) + 1
    util.tpcall(np.UseItem, entity, held, true, true, true, message.x, message.y, message.target_x, message.target_y)
    if EntityGetIsAlive(entity) then
        if not tagged then EntityRemoveTag(entity, "player_unit") end
        util.set_ent_firing_blocked(entity, true)
        ComponentSetValue2(controls, "mButtonDownFire", firing)
        if old_x and EntityGetIsAlive(held) and EntityGetRootEntity(held) == entity then
            EntitySetTransform(held, old_x, old_y, old_angle, old_sx, old_sy)
        end
    end
end

function net_handling.mod.welcome(peer_id, _)
    if ctx.foxy_await_welcome and peer_id then ctx.foxy_await_welcome[peer_id] = nil end
    ctx.events.new_player_just_connected = true
    if not ctx.run_ended then
        ctx.hook.on_peer_welcome(peer_id)
        ctx.hook.on_should_send_updates(peer_id)
    end
end

function net_handling.mod.join_notify(_, name)
    if ctx.run_ended then
        if name[2] == "" then
            name[2] = "new run"
        end
        GamePrint(name[1] .. " started gamemode " .. name[2])
    end
end

function net_handling.proxy.end_run(_, _)
    -- NewRun may arrive before the first body has spawned, or while the
    -- old world's asynchronous polymorph cleanup is still running.
    if ctx.run_ended then return end
    ctx.run_ended = true
    print("Foxy EW: authoritative end_run")
    GameRemoveFlagRun("ew_flag_notplayer_active")
    GameRemoveFlagRun("ew_flag_heart_picked_up")
    GameRemoveFlagRun("ew_foxy_timeout_ghost")
    local entity = ctx.my_player and ctx.my_player.entity
    if entity and entity ~= 0 and EntityGetIsAlive(entity) then
        local damage = EntityGetFirstComponentIncludingDisabled(entity, "DamageModelComponent")
        if damage and damage ~= 0 then
            ComponentSetValue2(damage, "ui_report_damage", false)
            ComponentSetValue2(damage, "hp", 2 ^ -38)
        end
        if not EntityHasTag(entity, "ew_notplayer") then
            EntityInflictDamage(entity, 1000000, "DAMAGE_CURSE", "Run Ended", "NONE", 0, 0, GameGetWorldStateEntity())
        end
        if EntityGetIsAlive(entity) then EntityKill(entity) end
    end
    GameTriggerGameOver()
end

return net_handling
