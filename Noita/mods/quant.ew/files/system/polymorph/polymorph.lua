local statue_transport = dofile_once("mods/quant.ew/files/system/heart_statue/transport.lua")
local rpc = net.new_rpc_namespace()

local module = {}
local function alive(ent) return ent and ent~=0 and EntityGetIsAlive(ent) end
local lost_body = false

-- Only the owner may retire a missing body. Disconnection, a late position
-- or a failed snapshot are not proof that a heart has disappeared.
function module.report_lost_body()
    if lost_body or not ctx.my_player or alive(ctx.my_player.entity)
        or not ctx.proxy_opt.no_notplayer then return end
    rpc.change_entity({ missing = true })
    lost_body = true
end

local function entity_changed(force)
    if not ctx.my_player or not alive(ctx.my_player.entity) then return end
    lost_body = false
    if force == nil then
        force = false
    end
    local currently_polymorphed = EntityGetName(ctx.my_player.entity) ~= "DEBUG_NAME:player"
    ctx.my_player.currently_polymorphed = currently_polymorphed or force
    if currently_polymorphed then
        local damage_model = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "DamageModelComponent")
        if damage_model and damage_model~=0 then
            ComponentSetValue2(damage_model, "wait_for_kill_flag_on_death", true)
        end
        if ctx.my_player.entity == GameGetWorldStateEntity() then
            print("Player entity is equal to WSE, skipping...")
            return
        end
        for _, com in ipairs(EntityGetComponent(ctx.my_player.entity, "CollisionTriggerComponent") or {}) do
            if ComponentGetValue2(com, "destroy_this_entity_when_triggered") then
                ComponentSetValue2(com, "destroy_this_entity_when_triggered", false)
                ComponentSetValue2(com, "remove_component_when_triggered", true)
            end
        end

        local ok,serialized=pcall(util.serialize_entity,ctx.my_player.entity)
        if not ok or not serialized then return end
        rpc.change_entity({ data = serialized })
    else
        rpc.change_entity(nil)
        local controls = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "ControlsComponent")
        if controls and controls~=0 then ComponentSetValue2(controls, "enabled", not ctx.is_texting) end
    end
    if EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "StreamingKeepAliveComponent") == nil then
        EntityAddComponent2(ctx.my_player.entity, "StreamingKeepAliveComponent")
    end
    ctx.hook.on_local_player_polymorphed(currently_polymorphed)
end

function module.on_local_player_spawn()
    if not ctx.my_player or not alive(ctx.my_player.entity) then return end
    local currently_polymorphed = EntityGetName(ctx.my_player.entity) ~= "DEBUG_NAME:player"
    ctx.my_player.currently_polymorphed = currently_polymorphed
end

function module.on_should_send_updates()
    if lost_body and ctx.my_player and not alive(ctx.my_player.entity) then
        rpc.change_entity({ missing = true })
        return
    end
    entity_changed()
end

local function get_ent_effects(entity)
    local list = {}
    for _, ent in ipairs(EntityGetAllChildren(entity) or {}) do
        local com = EntityGetFirstComponentIncludingDisabled(ent, "GameEffectComponent")
        if com ~= nil then
            table.insert(list, ent)
        end
    end
    return list
end

local function remove_all_effects(entity)
    local effects = get_ent_effects(entity)
    for _, effect in ipairs(effects) do
        EntityKill(effect)
    end
end

local gameover_requested = false

function module.on_world_update()
    if not ctx.my_player or not alive(ctx.my_player.entity) then return end
    if ctx.my_player.currently_polymorphed then
        local hp, _, has_hp_component = util.get_ent_health(ctx.my_player.entity)
        -- Added a check for having damage model component at all, as entity can't die from lack of health in that case.
        if has_hp_component and hp <= 0 and not gameover_requested then
            ctx.cap.health.on_poly_death()
            gameover_requested = true
        end
    else
        gameover_requested = false
    end
end

function module.switch_entity(ent, force)
    if not alive(ent) then return false end
    player_fns.replace_player_entity(ent, ctx.my_player)
    EntityAddTag(ent, "ew_no_enemy_sync")
    entity_changed(force)
end

function module.on_world_update_post()
    local ent = np.GetPlayerEntity()
    if ctx.my_player and alive(ent) and ent ~= ctx.my_player.entity then
        if EntityGetFirstComponentIncludingDisabled(ent, "ItemComponent") ~= nil then
            if EntityHasTag(ent, "mimic_potion") then
                local item = EntityGetFirstComponentIncludingDisabled(ent, "ItemComponent")
                ComponentRemoveTag(item, "enabled_if_charmed")
                EntitySetComponentIsEnabled(ent, item, true)

                EntityAddComponent2(ent, "LuaComponent", {
                    script_item_picked_up = "mods/quant.ew/files/system/potion_mimic/pickup.lua",
                    script_throw_item = "mods/quant.ew/files/system/potion_mimic/pickup.lua",
                })
            end
        end
        module.switch_entity(ent)
        if ctx.proxy_opt.game_mode == "local_health" then
            util.ensure_component_present(ent, "LuaComponent", "ew_player_damage", {
                script_damage_received = "mods/quant.ew/files/system/local_health/grab_damage_message.lua",
            })
        end
    end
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
    -- Do not sync notplayer's projectiles extra time.
    if
        ctx.my_player.currently_polymorphed
        and shooter_id == ctx.my_player.entity
        and not EntityHasTag(shooter_id, "player_unit")
    then
        local projectileComponent = EntityGetFirstComponentIncludingDisabled(projectile_id, "ProjectileComponent")
        if projectileComponent ~= nil then
            local entity_that_shot = ComponentGetValue2(projectileComponent, "mEntityThatShot")
            if entity_that_shot == 0 then
                rpc.replicate_projectile(
                    util.serialize_entity(projectile_id),
                    position_x,
                    position_y,
                    target_x,
                    target_y
                )
            end
            EntityAddTag(projectile_id, "ew_no_enemy_sync")
        end
    end
end

rpc.opts_reliable()
function rpc.replicate_projectile(seri_ent, position_x, position_y, target_x, target_y)
    local ent = util.deserialize_entity(seri_ent)
    EntityAddTag(ent, "ew_no_enemy_sync")
    GameShootProjectile(ctx.rpc_player_data.entity, position_x, position_y, target_x, target_y, ent)
end

local function retire_remote_body(player_data)
    if not ctx.proxy_opt.no_notplayer or player_data == ctx.my_player or player_data.peer_id == ctx.my_id then return end
    local old = player_data.entity
    if alive(old) and EntityHasTag(old, "ew_foxy_missing_body") then return end
    -- Keep just a transform for components that refer to the current peer
    -- by entity ID. No sprite, picker, physics, inventory, hitbox or AI.
    -- A dead entity ID would cause periodic respawn of a playable replica.
    local anchor = EntityCreateNew("ew_missing_body")
    if not alive(anchor) then return end
    EntityAddTag(anchor, "ew_foxy_missing_body")
    EntityAddTag(anchor, "ew_no_enemy_sync")
    if not player_data.dc then EntityAddTag(anchor, "ew_client") end
    EntityAddTag(anchor, "ew_notplayer")
    if alive(old) then
        local x,y=EntityGetTransform(old)
        EntitySetTransform(anchor,x,y)
        statue_transport.drop_carried(old,player_data.peer_id)
        statue_transport.replace_statue(old,nil)
        EntityKill(old)
    end
    player_data.latest_inventory=nil
    player_data.status={is_alive=false,hp=0,max_hp=0}
    player_fns.replace_player_entity(anchor,player_data)
    player_data.currently_polymorphed=true
end

local function apply_seri_ent(player_data, seri_ent)
    if not player_data then return end
    if seri_ent and seri_ent.missing then
        retire_remote_body(player_data)
        return
    end
    -- A remote carrier's polymorph replaces its entity. Free all attached
    -- peer hearts first, especially our own avatar, rather than deleting them
    -- recursively with the old carrier or serializing nested replica hearts.
    if player_data.peer_id~=ctx.my_id and (seri_ent~=nil or player_data.currently_polymorphed) then
        if alive(player_data.entity) then statue_transport.drop_carried(player_data.entity,player_data.peer_id) end
    end
    if seri_ent ~= nil then
        if type(seri_ent)~="table" or seri_ent.data==nil then return end
        local ok,ent=pcall(util.deserialize_entity,seri_ent.data)
        if not ok or not alive(ent) then return end
        EntityAddTag(ent, "ew_no_enemy_sync")
        EntityAddTag(ent, "ew_client")

        local damage_model = EntityGetFirstComponent(ent, "DamageModelComponent")
        if damage_model and damage_model~=0 then
            ComponentSetValue2(damage_model, "wait_for_kill_flag_on_death", true)
        end

        -- Remove all poly-like effects to prevent spawn of another player character when it runs out
        remove_all_effects(ent)

        local controls = EntityGetFirstComponentIncludingDisabled(ent, "ControlsComponent")
        if controls and controls~=0 then
            ComponentSetValue2(controls, "enabled", false)
        end
        local inv = EntityGetFirstComponentIncludingDisabled(ent, "InventoryGuiComponent")
        if inv and inv~=0 then
            EntityRemoveComponent(ent, inv)
        end
        for _, comp in ipairs(EntityGetAllComponents(ent) or {}) do
            if ComponentHasTag(comp, "ew_remove_on_send") then
                EntityRemoveComponent(ent, comp)
            end
        end
        util.set_ent_firing_blocked(ent, true)
        EntityRemoveTag(ent, "player_unit")
        EntityRemoveTag(ent, "teleportable")

        EntitySetName(ent, player_data.peer_id .. "?")

        statue_transport.replace_statue(player_data.entity,ent)
        if alive(player_data.entity) then EntityKill(player_data.entity) end
        player_fns.replace_player_entity(ent, player_data)
        player_data.currently_polymorphed = true
        -- Cached forms also replay from on_client_spawned, outside the
        -- sender's RPC. Use the peer that owns the body we just replaced.
        ctx.hook.on_client_polymorphed(player_data.peer_id, player_data)
        for _, lua in ipairs(EntityGetComponent(player_data.entity, "LuaComponent") or {}) do
            local s = ComponentGetValue2(lua, "script_item_picked_up")
            if s == "data/scripts/items/chest_leggy.lua" or s == "data/scripts/items/potion_mimic.lua" then
                EntityRemoveComponent(player_data.entity, lua)
            end
        end
    else
        if player_data.currently_polymorphed then
            local old = player_data.entity
            statue_transport.replace_statue(old,nil)
            if alive(old) then EntityKill(old) end
            player_data.currently_polymorphed = false
            player_fns.replace_player_entity(nil, player_data)
        else
            print("Player is already not polymorphed, not doing anything")
        end
    end
end

local last_seri_ent = {}

-- Only an ordered NoitaDisconnected from the remote game ends its current
-- avatar. A silent transport, lost update or late ACK must not remove it.
-- Leave a noninteractive transform until the returning owner sends its form.
function module.on_peer_game_closed(peer_id)
    local player = ctx.players[peer_id]
    if not ctx.proxy_opt.no_notplayer or not player or not player.dc or player == ctx.my_player
        or peer_id == ctx.my_id or player.peer_id ~= peer_id or not alive(player.entity)
        or not EntityHasTag(player.entity, "ew_notplayer") then return end
    last_seri_ent[peer_id] = { missing = true }
    retire_remote_body(player)
    if alive(player.entity) and EntityHasTag(player.entity, "ew_foxy_missing_body") then
        EntityRemoveTag(player.entity, "ew_client")
    end
end

rpc.opts_reliable()
function rpc.change_entity(seri_ent)
    if ctx.rpc_peer_id == ctx.my_id or not ctx.rpc_peer_id
        or (ctx.rpc_player_data and ctx.rpc_player_data.peer_id ~= ctx.rpc_peer_id) then return end
    if seri_ent ~= nil and (type(seri_ent)~="table"
        or not ((seri_ent.missing==true and ctx.proxy_opt.no_notplayer and seri_ent.data==nil)
            or (seri_ent.missing==nil and type(seri_ent.data)=="string"))) then return end
    last_seri_ent[ctx.rpc_peer_id] = seri_ent
    apply_seri_ent(ctx.rpc_player_data, seri_ent)
    if ctx.rpc_player_data and alive(ctx.rpc_player_data.entity) then
        local stream =
            EntityGetFirstComponentIncludingDisabled(ctx.rpc_player_data.entity, "StreamingKeepAliveComponent")
        if stream and stream~=0 then
            EntityRemoveComponent(ctx.rpc_player_data.entity, stream)
        end
    end
end

function module.on_peer_leave(peer_id)
    last_seri_ent[peer_id] = nil
end

function module.on_client_spawned(peer_id, player_data)
    player_data.currently_polymorphed = false
    apply_seri_ent(player_data, last_seri_ent[peer_id])
end

return module
