local ffi = require("ffi")

ffi.cdef([[
#pragma pack(push, 1)
typedef struct A {
    float aim_x;
    float aim_y;
    float aimNormal_x;
    float aimNormal_y;
    float aimNonZero_x;
    float aimNonZero_y;
    float mouse_x;
    float mouse_y;
    float my_x;
    float my_y;
    float mouseRaw_x;
    float mouseRaw_y;
    float mouseRawPrev_x;
    float mouseRawPrev_y;
    float mouseDelta_x;
    float mouseDelta_y;
    float gamepad_vector_x;
    float gamepad_vector_y;
    int host_frame_num;
    bool has_gamepad;
    bool kick:1;
    bool fire:1;
    bool fire2:1;
    bool action:1;
    bool throw:1;
    bool interact:1;
    bool left:1;
    bool right:1;
    bool up:1;
    bool down:1;
    bool jump:1;
    bool fly:1;
    bool leftClick:1;
    bool rightClick:1;
} Controls;
#pragma pack(pop)
]])
ffi.cdef([[
#pragma pack(push, 1)
typedef struct D {
    int frames_in_air;
    float x;
    float y;
    float vel_x;
    float vel_y;
    bool is_on_ground:1;
    bool is_on_slippery_ground:1;
} CharacterPos;
#pragma pack(pop)
]])
ffi.cdef([[
#pragma pack(push, 1)
typedef struct E {
    float x;
    float y;
    float target_x;
    float target_y;
    float mana;
    int special_seed;
    int player_action_rng;
    int16_t slot_x;
    int16_t slot_y;
    uint8_t flags;
} FireWand;
#pragma pack(pop)
]])

local Controls = ffi.typeof("Controls")
local CharacterPos = ffi.typeof("CharacterPos")
local FireWand = ffi.typeof("FireWand")
local wire = dofile_once("mods/quant.ew/files/lib/bitser.lua")
wire.registerWireType(Controls)
wire.registerWireType(CharacterPos)
wire.registerWireType(FireWand)

local player_fns = {
    deserialize_inputs = function(message, player_data)
        if message ~= nil and player_data ~= nil and player_data.entity and player_data.entity ~= 0 and EntityGetIsAlive(player_data.entity) then
            --print(json.stringify(message))

            local controls_data = player_data.controls or {}
            player_data.controls = controls_data
            local controlsComp = EntityGetFirstComponentIncludingDisabled(player_data.entity, "ControlsComponent")

            -- Heart and ghost replicas may legitimately have no ControlsComponent.
            -- Leave their cursor synchronization below intact.
            if controlsComp and controlsComp ~= 0 then
                if message.kick then
                    ComponentSetValue2(controlsComp, "mButtonDownKick", true)
                    if not controls_data.kick then
                        ComponentSetValue2(controlsComp, "mButtonFrameKick", GameGetFrameNum() + 1)
                    end
                    controls_data.kick = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownKick", false)
                    controls_data.kick = false
                end

                --EntityHelper.BlockFiring(data.players[tostring(user)].entity, true)

                if message.fire then
                    ComponentSetValue2(controlsComp, "mButtonDownFire", true)
                    if not controls_data.fire then
                        ComponentSetValue2(controlsComp, "mButtonFrameFire", GameGetFrameNum() + 1)
                    end
                    ComponentSetValue2(controlsComp, "mButtonLastFrameFire", GameGetFrameNum())
                    controls_data.fire = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownFire", false)
                    controls_data.fire = false
                end

                if message.fire2 then
                    ComponentSetValue2(controlsComp, "mButtonDownFire2", true)
                    if not controls_data.fire2 then
                        ComponentSetValue2(controlsComp, "mButtonFrameFire2", GameGetFrameNum() + 1)
                    end
                    controls_data.fire2 = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownFire2", false)
                    controls_data.fire2 = false
                end

                -- A spectator GUI belongs to this screen. Remote fire/aim
                -- still drive combat, but its raw clicks are not UI input.
                local watching = ctx.spectating_over_peer_id ~= nil
                    and ctx.spectating_over_peer_id == player_data.peer_id
                if message.action and not watching then
                    ComponentSetValue2(controlsComp, "mButtonDownAction", true)
                    if not controls_data.action then
                        ComponentSetValue2(controlsComp, "mButtonFrameAction", GameGetFrameNum() + 1)
                    end
                    controls_data.action = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownAction", false)
                    controls_data.action = false
                end

                -- Do not sync this one, as thrown items are handled by item_sync
                -- if(message.throw)then
                --     ComponentSetValue2(controlsComp, "mButtonDownThrow", true)
                --     if (not controls_data.throw) then
                --         ComponentSetValue2(controlsComp, "mButtonFrameThrow", GameGetFrameNum() + 1)
                --     end
                --     controls_data.throw = true
                -- else
                --     ComponentSetValue2(controlsComp, "mButtonDownThrow", false)
                --     controls_data.throw = false
                -- end

                -- Never replay E on a replica. The picker can open a local
                -- wand comparison even when this player has no inventory GUI.
                -- Item ownership and pickups arrive through DES / inventory.
                controls_data.interact = message.interact
                ComponentSetValue2(controlsComp, "mButtonDownInteract", false)

                if message.left then
                    ComponentSetValue2(controlsComp, "mButtonDownLeft", true)
                    if not controls_data.left then
                        ComponentSetValue2(controlsComp, "mButtonFrameLeft", GameGetFrameNum() + 1)
                    end
                    controls_data.left = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownLeft", false)
                    controls_data.left = false
                end

                if message.right then
                    ComponentSetValue2(controlsComp, "mButtonDownRight", true)
                    if not controls_data.right then
                        ComponentSetValue2(controlsComp, "mButtonFrameRight", GameGetFrameNum() + 1)
                    end
                    controls_data.right = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownRight", false)
                    controls_data.right = false
                end

                if message.up then
                    ComponentSetValue2(controlsComp, "mButtonDownUp", true)
                    if not controls_data.up then
                        ComponentSetValue2(controlsComp, "mButtonFrameUp", GameGetFrameNum() + 1)
                    end
                    controls_data.up = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownUp", false)
                    controls_data.up = false
                end

                if message.down then
                    ComponentSetValue2(controlsComp, "mButtonDownDown", true)
                    if not controls_data.down then
                        ComponentSetValue2(controlsComp, "mButtonFrameDown", GameGetFrameNum() + 1)
                    end
                    controls_data.down = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownDown", false)
                    controls_data.down = false
                end

                if message.jump then
                    ComponentSetValue2(controlsComp, "mButtonDownJump", true)
                    if not controls_data.jump then
                        ComponentSetValue2(controlsComp, "mButtonFrameJump", GameGetFrameNum() + 1)
                    end
                    controls_data.jump = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownJump", false)
                    controls_data.jump = false
                end

                if message.fly then
                    ComponentSetValue2(controlsComp, "mButtonDownFly", true)
                    if not controls_data.fly then
                        ComponentSetValue2(controlsComp, "mButtonFrameFly", GameGetFrameNum() + 1)
                    end
                    controls_data.fly = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownFly", false)
                    controls_data.fly = false
                end

                if message.leftClick and not watching then
                    ComponentSetValue2(controlsComp, "mButtonDownLeftClick", true)
                    if not controls_data.leftClick then
                        ComponentSetValue2(controlsComp, "mButtonFrameLeftClick", GameGetFrameNum() + 1)
                    end
                    controls_data.leftClick = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownLeftClick", false)
                    controls_data.leftClick = false
                end

                if message.rightClick and not watching then
                    ComponentSetValue2(controlsComp, "mButtonDownRightClick", true)
                    if not controls_data.rightClick then
                        ComponentSetValue2(controlsComp, "mButtonFrameRightClick", GameGetFrameNum() + 1)
                    end
                    controls_data.rightClick = true
                else
                    ComponentSetValue2(controlsComp, "mButtonDownRightClick", false)
                    controls_data.rightClick = false
                end

                --[[
                local aim_x, aim_y = ComponentGetValue2(controls, "mAimingVector") -- float, float
                local aimNormal_x, aimNormal_y = ComponentGetValue2(controls, "mAimingVectorNormalized") -- float, float
                local aimNonZero_x, aimNonZero_y = ComponentGetValue2(controls, "mAimingVectorNonZeroLatest") -- float, float
                local mouse_x, mouse_y = ComponentGetValue2(controls, "mMousePosition") -- float, float
                local mouseRaw_x, mouseRaw_y = ComponentGetValue2(controls, "mMousePositionRaw") -- float, float
                local mouseRawPrev_x, mouseRawPrev_y = ComponentGetValue2(controls, "mMousePositionRawPrev") -- float, float
                local mouseDelta_x, mouseDelta_y = ComponentGetValue2(controls, "mMouseDelta") -- float, float
                ]]

                ComponentSetValue2(controlsComp, "mAimingVector", message.aim_x, message.aim_y)
                ComponentSetValue2(controlsComp, "mAimingVectorNormalized", message.aimNormal_x, message.aimNormal_y)
                ComponentSetValue2(controlsComp, "mAimingVectorNonZeroLatest", message.aimNonZero_x, message.aimNonZero_y)
                ComponentSetValue2(controlsComp, "mMousePositionRaw", message.mouseRaw_x, message.mouseRaw_y)
                ComponentSetValue2(controlsComp, "mMousePositionRawPrev", message.mouseRawPrev_x, message.mouseRawPrev_y)
                ComponentSetValue2(controlsComp, "mMouseDelta", message.mouseDelta_x, message.mouseDelta_y)
                if message.has_gamepad then
                    ComponentSetValue2(
                        controlsComp,
                        "mGamepadAimingVectorRaw",
                        message.gamepad_vector_x,
                        message.gamepad_vector_y
                    )
                    ComponentSetValue2(controlsComp, "mGamePadCursorInWorld", message.mouse_x, message.mouse_y)
                end
                ComponentSetValue2(controlsComp, "mMousePosition", message.mouse_x, message.mouse_y)

            end

            -- Aim belongs to the input frame. A replacement ghost can lack
            -- the decorative cursor child while it is being reconstructed.
            if type(message.my_x)=="number" and type(message.my_y)=="number" then
                player_data.mouse_x,player_data.mouse_y=message.my_x,message.my_y
            end
            for _, child in ipairs(EntityGetAllChildren(player_data.entity) or {}) do
                if EntityGetName(child) == "notcursor" then
                    EntityApplyTransform(child, message.mouse_x, message.mouse_y)
                elseif EntityGetName(child) == "cursor" then
                    EntityApplyTransform(child, message.my_x, message.my_y)
                end
            end
            -- Controls is packed. Every other guest supplies a zero-filled int
            -- even when the sender did not set it. Only the game host owns it.
            if ctx.host_id and player_data.peer_id == ctx.host_id then
                local tick = message.host_frame_num
                if type(tick) == "number" and tick >= 0 and tick <= 2147483647 and tick % 1 == 0 then
                    ctx.host_frame_num = tick
                end
            end
        end
    end,
    serialize_inputs = function(player_data)
        local player = player_data and player_data.entity
        if not player or player == 0 or not EntityGetIsAlive(player) then
            return
        end
        local controls = EntityGetFirstComponentIncludingDisabled(player, "ControlsComponent")

        if controls ~= nil and controls ~= 0 then
            local kick = ComponentGetValue2(controls, "mButtonDownKick") -- boolean
            local fire = ComponentGetValue2(controls, "mButtonDownFire") -- boolean
            local fire2 = ComponentGetValue2(controls, "mButtonDownFire2") -- boolean
            local action = ComponentGetValue2(controls, "mButtonDownAction") -- boolean
            local throw = ComponentGetValue2(controls, "mButtonDownThrow") -- boolean
            local interact = ComponentGetValue2(controls, "mButtonDownInteract") -- boolean
            local left = ComponentGetValue2(controls, "mButtonDownLeft") -- boolean
            local right = ComponentGetValue2(controls, "mButtonDownRight") -- boolean
            local up = ComponentGetValue2(controls, "mButtonDownUp") -- boolean
            local down = ComponentGetValue2(controls, "mButtonDownDown") -- boolean
            local jump = ComponentGetValue2(controls, "mButtonDownJump") -- boolean
            local fly = ComponentGetValue2(controls, "mButtonDownFly") -- boolean
            local leftClick = ComponentGetValue2(controls, "mButtonDownLeftClick") -- boolean
            local rightClick = ComponentGetValue2(controls, "mButtonDownRightClick") -- boolean
            local aim_x, aim_y = ComponentGetValue2(controls, "mAimingVector") -- float, float
            local aimNormal_x, aimNormal_y = ComponentGetValue2(controls, "mAimingVectorNormalized") -- float, float
            local aimNonZero_x, aimNonZero_y = ComponentGetValue2(controls, "mAimingVectorNonZeroLatest") -- float, float
            local mouse_x, mouse_y -- float, float
            local mouseRaw_x, mouseRaw_y = ComponentGetValue2(controls, "mMousePositionRaw") -- float, float
            local mouseRawPrev_x, mouseRawPrev_y = ComponentGetValue2(controls, "mMousePositionRawPrev") -- float, float
            local mouseDelta_x, mouseDelta_y = ComponentGetValue2(controls, "mMouseDelta") -- float, float
            local gamepad_vector_x, gamepad_vector_y -- float, float

            local my_x, my_y
            local has_gamepad = GameGetIsGamepadConnected()
            if has_gamepad then
                local target = ctx.players and ctx.players[ctx.spectating_over_peer_id]
                local body = target and not target.dc and target.entity
                if not body or body==0 or not EntityGetIsAlive(body) then body=player end
                local x, y = EntityGetTransform(body)
                my_x, my_y = InputGetJoystickAnalogStick(0, 1)
                my_x, my_y = my_x * 60 + x, my_y * 60 + y
                mouse_x, mouse_y = ComponentGetValue2(controls, "mGamePadCursorInWorld")
                gamepad_vector_x, gamepad_vector_y = ComponentGetValue2(controls, "mGamepadAimingVectorRaw")
            else
                my_x, my_y = DEBUG_GetMouseWorld()
                mouse_x, mouse_y = ComponentGetValue2(controls, "mMousePosition")
            end
            local host_frame_num
            if ctx.my_id == ctx.host_id then
                host_frame_num = GameGetFrameNum()
            end

            -- Preserve held bits for native edge detection, but do not
            -- animate or actuate an old gesture on another machine.
            local pending = ctx.recovery_actions
            if pending and pending.body == player then
                if pending.Kick then kick = false end
                if pending.Interact then interact = false end
                if pending.Throw then throw, rightClick = false, false end
                if pending.Action then action = false end
            end
            local c = Controls({
                kick = kick,
                fire = fire,
                fire2 = fire2,
                action = action,
                throw = throw,
                interact = interact,
                left = left,
                right = right,
                up = up,
                down = down,
                jump = jump,
                fly = fly,
                leftClick = leftClick,
                rightClick = rightClick,
                aim_x = aim_x,
                aim_y = aim_y,
                aimNormal_x = aimNormal_x,
                aimNormal_y = aimNormal_y,
                aimNonZero_x = aimNonZero_x,
                aimNonZero_y = aimNonZero_y,
                mouse_x = mouse_x,
                mouse_y = mouse_y,
                mouseRaw_x = mouseRaw_x,
                mouseRaw_y = mouseRaw_y,
                mouseRawPrev_x = mouseRawPrev_x,
                mouseRawPrev_y = mouseRawPrev_y,
                mouseDelta_x = mouseDelta_x,
                mouseDelta_y = mouseDelta_y,
                gamepad_vector_x = gamepad_vector_x,
                gamepad_vector_y = gamepad_vector_y,
                has_gamepad = has_gamepad,
                my_x = my_x,
                my_y = my_y,
                host_frame_num = host_frame_num,
            })

            return c
        end
    end,
    make_playerdata_for = function(entity_id, peer_id)
        return {
            entity = entity_id,
            peer_id = peer_id,
            name = "[Peer " .. peer_id .. "]",
            controls = {},
            projectile_rng_init = {},
            projectile_seed_chain = {},
            -- Insertion-order ring used to bound projectile_seed_chain; see
            -- player_fns.set_projectile_seed.
            projectile_seed_order = {},
            projectile_seed_tail = 1,
            -- Keys held outside the ring and never evicted; see
            -- player_fns.set_projectile_seed.
            projectile_seed_anchors = {},
            currently_polymorphed = false,
            mouse_x = 0,
            pos_x = 0,
            mouse_y = 0,
            pos_y = 0,
            fps = 60,
            last_hit = 0,
            dc = false,
            mutations = { ghost = false, luuki = false, rat = false, fungus = false, halo = 0 },
        }
    end,
}

-- projectile_seed_chain is keyed by entity id, and Noita never reuses entity
-- ids, so writing to it unconditionally leaked ~3 entries per projectile fired
-- for the whole session (unbounded memory, growing GC cost, and a rehash pause
-- at every doubling). Per-projectile keys are read back only while the chain
-- they belong to is still firing, so bound those with an insertion-order ring
-- and evict the oldest.
--
-- Anchor keys are the exception: OnProjectileFired re-reads `shooter_id - 1`,
-- key 0 and the world-state entity on *every* shot, for the whole session, so
-- evicting one silently resets that player's seed chain to 25 and desyncs the
-- shot. There are at most a handful per player, so they are held out of the
-- ring and never evicted. Callers mark them via the `anchor` argument.
local SEED_CHAIN_MAX = 4096

function player_fns.set_projectile_seed(player_data, key, rng, anchor)
    local chain = player_data.projectile_seed_chain
    local anchors = player_data.projectile_seed_anchors
    if anchors == nil then
        anchors = {}
        player_data.projectile_seed_anchors = anchors
    end
    if anchor then
        anchors[key] = true
        chain[key] = rng
        return
    end
    local evicted
    if chain[key] == nil then
        local order = player_data.projectile_seed_order
        local tail = player_data.projectile_seed_tail
        if order == nil then
            order = {}
            tail = 1
            player_data.projectile_seed_order = order
        end
        evicted = order[tail]
        order[tail] = key
        player_data.projectile_seed_tail = (tail % SEED_CHAIN_MAX) + 1
    end
    -- Insert before evicting. With exactly 4096 sparse keys, deleting
    -- first can make LuaJIT rebuild a full hash on each new projectile.
    chain[key] = rng
    -- Keys promoted to anchors keep their seed even after the slot wraps.
    if evicted ~= nil and evicted ~= key and not anchors[evicted] then
        chain[evicted] = nil
    end
end

local missing_position_entity
function player_fns.serialize_position(player_data)
    local entity = player_data.entity
    if not EntityGetIsAlive(entity) then
        if missing_position_entity ~= entity then
            print("EW: cannot serialize destroyed player entity "..tostring(entity))
            missing_position_entity=entity
        end
        return
    end
    missing_position_entity=nil
    local x, y = EntityGetTransform(entity)
    local character_data = EntityGetFirstComponentIncludingDisabled(entity, "CharacterDataComponent")
    local character_platforming_comp = EntityGetFirstComponentIncludingDisabled(entity, "CharacterPlatformingComponent")
    if not character_data or character_data == 0 or not character_platforming_comp or character_platforming_comp == 0 then
        return
    end
    local vel_x, vel_y = ComponentGetValue2(character_data, "mVelocity")

    player_data.pos_x = x
    player_data.pos_y = y

    local c = CharacterPos({
        frames_in_air = ComponentGetValue2(character_platforming_comp, "mFramesInAirCounter"),
        x = x,
        y = y,
        vel_x = vel_x,
        vel_y = vel_y,
        is_on_ground = ComponentGetValue2(character_data, "is_on_ground"),
        is_on_slippery_ground = ComponentGetValue2(character_data, "is_on_slippery_ground"),
    })
    return c, util.get_phys_info(entity, false)
end

function player_fns.deserialize_position(message, phys_infos, player_data, received_at)
    if player_data == nil then return end
    local previous = player_data.foxy_grounded
    local stationary = previous ~= nil and previous == player_data.entity
        and player_data.pos_x == message.x and player_data.pos_y == message.y
    player_data.foxy_grounded, player_data.foxy_still_frame = nil, nil
    player_data.pos_x = message.x
    player_data.pos_y = message.y

    if not player_data.entity or player_data.entity == 0 or not EntityGetIsAlive(player_data.entity) then
        return
    end
    local entity = player_data.entity
    local character_data = EntityGetFirstComponentIncludingDisabled(entity, "CharacterDataComponent")
    local velocity_comp = EntityGetFirstComponentIncludingDisabled(entity, "VelocityComponent")
    local platforming_comp = EntityGetFirstComponentIncludingDisabled(entity, "CharacterPlatformingComponent")

    -- Hearts and some polymorph forms lack movement components.
    if platforming_comp and platforming_comp ~= 0 then
        ComponentSetValue2(platforming_comp, "run_velocity", 0)
        ComponentSetValue2(platforming_comp, "fly_velocity_x", 0)
        ComponentSetValue2(platforming_comp, "fly_speed_max_up", 0)
        ComponentSetValue2(platforming_comp, "fly_speed_max_down", 0)
        ComponentSetValue2(platforming_comp, "jump_velocity_x", 0)
        ComponentSetValue2(platforming_comp, "jump_velocity_y", 0)
        ComponentSetValue2(platforming_comp, "fly_speed_mult", 0)
        ComponentSetValue2(platforming_comp, "fly_speed_change_spd", 0)
        ComponentSetValue2(platforming_comp, "mIsPrecisionJumping", false)
    end

    if velocity_comp and velocity_comp ~= 0 then
        ComponentSetValue2(velocity_comp, "gravity_y", 0)
    end

    if not util.set_phys_info(entity, phys_infos, player_data.fps) then
        local m = util.fps_ratio(player_data.fps, ctx.my_player.fps)
        if character_data and character_data ~= 0 then
            ComponentSetValue2(character_data, "mVelocity", message.vel_x * m, message.vel_y * m)
        end
        EntityApplyTransform(entity, message.x, message.y)
        -- Even a stationary wizard on a slope can report 60 downward
        -- velocity. Require an unchanged owner pose and grounded body.
        if message.is_on_ground and message.vel_x == 0 and message.vel_y >= 0 and message.vel_y <= 60
            and character_data and character_data ~= 0 and platforming_comp and platforming_comp ~= 0 then
            player_data.foxy_grounded = entity
            if stationary and received_at then
                player_data.foxy_still_frame, player_data.foxy_still_at = GameGetFrameNum(), received_at
            end
        end
    end
end

-- Noita may lift a replica by a couple of pixels during the physics step
-- after the owner's exact transform was applied. Reconcile only that small
-- vertical drift, never a jump, impact, teleport, changed form or local body.
function player_fns.restore_grounded_positions()
    if not ctx.ready or not ctx.my_player or ctx.recovery_guard_active then return end
    local frame = GameGetFrameNum()
    for id, p in pairs(ctx.players) do
        local at, entity = p.foxy_still_frame, p.entity
        if at and frame >= at and frame - at <= 4 and entity and entity ~= 0 and p.foxy_grounded == entity
            and id ~= ctx.my_id and p ~= ctx.my_player and entity ~= ctx.my_player.entity
            and not p.dc and p.pos_x and p.pos_y and EntityGetIsAlive(entity) then
            local x, y = EntityGetTransform(entity)
            local distance = y and math.abs(y - p.pos_y)
            if distance and distance > .25 and distance <= 2.5 and x and math.abs(x - p.pos_x) < .01 then
                local age = GameGetRealWorldTimeSinceStarted() - p.foxy_still_at
                if age >= 0 and age < .12 and EntityHasTag(entity,"ew_peer")
                    and not EntityHasTag(entity,"player_unit") and not EntityHasTag(entity,"ew_notplayer")
                    and not EntityHasTag(entity,"polymorphed") and not EntityHasTag(entity,"polymorphed_player")
                    and not EntityHasTag(entity,"heart_statue") then
                    EntityApplyTransform(entity, x, p.pos_y)
                end
            end
        end
    end
end

function player_fns.serialize_items(player_data)
    local item_data, spell_data = inventory_helper.get_item_data(player_data)
    return item_data, spell_data
end

function player_fns.deserialize_items(inventory_state, player_data, has_spells)
    inventory_helper.set_item_data(inventory_state, player_data, false, has_spells)
    util.set_ent_firing_blocked(player_data.entity, true)
end

function player_fns.peer_has_player(peer_id)
    return ctx.players[peer_id] ~= nil
end

function player_fns.peer_get_player_data(peer_id, dont_spawn_new)
    if peer_id ~= ctx.my_player.peer_id and not dont_spawn_new and (not player_fns.peer_has_player(peer_id)) then
        player_fns.spawn_player_for(peer_id, ctx.initial_player_pos.x, ctx.initial_player_pos.y)
    end
    return ctx.players[peer_id]
end

function player_fns.nickname_of_peer(peer_id)
    if ctx.players[peer_id] ~= nil then
        return ctx.players[peer_id].name
    end
    return "???"
end

function player_fns.get_player_data_by_local_entity_id(entity)
    if entity == nil then
        return nil
    end
    return ctx.player_data_by_local_entity[entity]
end

-- The native picker also polls input independently of ControlsComponent.
-- Local inventory sync attaches items directly, including carried hearts.
local function disable_replica_picker(entity)
    if not entity or entity == 0 or not EntityGetIsAlive(entity)
        or (ctx.my_player and entity == ctx.my_player.entity) then return end
    for _, picker in ipairs(EntityGetComponent(entity, "ItemPickUpperComponent") or {}) do
        EntitySetComponentIsEnabled(entity, picker, false)
    end
end

function player_fns.spawn_player_for(peer_id, x, y, existing_playerdata)
    if peer_id == ctx.my_id then
        util.print_traceback()
        return
    end
    if ctx.run_ended then
        return
    end
    print("Spawning player for " .. peer_id)
    local new = EntityLoad("mods/quant.ew/files/system/player/tmp/" .. peer_id .. "_base.xml", x, y)
    disable_replica_picker(new)
    util.make_ephemerial(new)
    LoadGameEffectEntityTo(new, "mods/quant.ew/files/system/spectate/no_tinker.xml")
    if ctx.proxy_opt.home_on_players then
        EntityAddTag(new, "homing_target")
    end

    for _, child in ipairs(EntityGetAllChildren(new) or {}) do
        if EntityGetName(child) == "cursor" then
            local sprite = EntityGetFirstComponentIncludingDisabled(child, "SpriteComponent")
            ComponentSetValue2(
                sprite,
                "image_file",
                "mods/quant.ew/files/system/player/tmp/" .. peer_id .. "_cursor.png"
            )
            break
        end
    end

    if ctx.proxy_opt.game_mode == "shared_health" then
        local player_components = EntityGetAllComponents(new)
        if player_components ~= nil then
            for _, comp in ipairs(player_components) do
                if ComponentHasTag(comp, "health_bar") or ComponentHasTag(comp, "health_bar_back") then
                    EntitySetComponentIsEnabled(new, comp, false)
                end
            end
        end
    end

    local new_playerdata = existing_playerdata or player_fns.make_playerdata_for(new, peer_id)
    new_playerdata.entity = new
    -- util.tpcall(nickname.addLabel, new, new_playerdata.name, "data/fonts/font_pixel_white.xml", 1)
    ctx.players[peer_id] = new_playerdata
    EntitySetName(new, tostring(peer_id))
    util.set_ent_firing_blocked(new, true)
    ctx.player_data_by_local_entity[new] = new_playerdata
    ctx.events.new_player_just_spawned = true

    local global = "ew_seen_" .. peer_id
    local seen = GlobalsGetValue(global, "0")
    ctx.events.new_player_seen = seen ~= "1"
    if ctx.events.new_player_seen then
        local count = tonumber(GlobalsGetValue("ew_player_count", "1")) + 1
        GlobalsSetValue("ew_player_count", tostring(count))
        GamePrint("Player count " .. count)
        print("Player count " .. count)
        ctx.hook.on_new_player_seen(new_playerdata, count)
    end
    GlobalsSetValue(global, "1")
    -- np.SetPlayerEntity(new, peer_id+1)
    ctx.hook.on_client_spawned(peer_id, new_playerdata)
end

function player_fns.replace_player_entity(new_entity, player_data)
    if player_data ~= ctx.my_player and player_data.peer_id ~= ctx.my_id then
        disable_replica_picker(new_entity)
    end
    if player_data.entity ~= ctx.my_player.entity then
        util.make_ephemerial(new_entity)
    end
    if new_entity ~= nil then
        local old_entity = player_data.entity
        player_data.entity = new_entity
        ctx.player_data_by_local_entity[new_entity] = player_data
        print("Replaced player entity: " .. old_entity .. " -> " .. new_entity)
    else
        player_fns.spawn_player_for(player_data.peer_id, 0, 0, player_data)
        local latest_inventory = player_data.latest_inventory
        if latest_inventory ~= nil then
            player_fns.deserialize_items(latest_inventory, player_data, false)
        end
    end
    ewext.register_player_entity(player_data.peer_id, player_data.entity)
end

function player_fns.respawn_if_necessary()
    -- Polymorph can replace a player's body repeatedly. Keep references
    -- needed by still-live projectiles, never an unbounded history of IDs.
    for id, data in pairs(ctx.player_data_by_local_entity) do
        if (data.entity ~= id or ctx.players[data.peer_id] ~= data) and not EntityGetIsAlive(id) then
            ctx.player_data_by_local_entity[id] = nil
        end
    end
    for _, entity in ipairs(EntityGetWithTag("ew_client")) do
        if ctx.player_data_by_local_entity[entity] == nil then
            EntityKill(entity)
            print("Removed phantom player entity")
        end
    end
    for peer_id, player_data in pairs(ctx.players) do
        if peer_id ~= ctx.my_player.peer_id and not EntityGetIsAlive(player_data.entity) then
            print("Respawning player entity")
            player_fns.spawn_player_for(peer_id, 0, 0, player_data)
            local latest_inventory = player_data.latest_inventory
            if latest_inventory ~= nil then
                print("Recovering inventory")
                player_fns.deserialize_items(latest_inventory, player_data, false)
            end
        end
    end
end

function player_fns.is_inventory_open()
    local player_entity = ctx.players[ctx.my_id].entity
    local inventory_gui_comp = EntityGetFirstComponentIncludingDisabled(player_entity, "InventoryGuiComponent")

    return ComponentGetValue2(inventory_gui_comp, "mActive")
end

function player_fns.get_active_held_item(player_entity)
    local inventory2Comp = EntityGetFirstComponentIncludingDisabled(player_entity, "Inventory2Component")
    if inventory2Comp and inventory2Comp ~= 0 then
        local mActiveItem = ComponentGetValue2(inventory2Comp, "mActiveItem")
        return mActiveItem
    else
        return 0
    end
end

function player_fns.get_current_slot(player_data)
    local held_item = player_fns.get_active_held_item(player_data.entity)
    if held_item ~= nil and held_item ~= 0 then
        local item_comp = EntityGetFirstComponentIncludingDisabled(held_item, "ItemComponent")

        -- the hell??
        if item_comp == nil then
            return
        end

        local slot_x, slot_y = ComponentGetValue2(item_comp, "inventory_slot")
        local ability_comp = EntityGetFirstComponentIncludingDisabled(held_item, "AbilityComponent")

        local is_wand = false
        if ability_comp and ComponentGetValue2(ability_comp, "use_gun_script") then
            is_wand = true
        end
        return { is_wand, slot_x, slot_y }
    end
end

-- Match the actual held item before walking the full backpack. Re-read
-- its root, slot and type every tick: drops, resurrection and inventory
-- recovery can reuse a slot without changing the last network tuple.
local function slot_matches(item, is_wand, slot_x, slot_y)
    local comp = EntityGetFirstComponentIncludingDisabled(item, "ItemComponent")
    if not comp or comp == 0 then return false end
    local x, y = ComponentGetValue2(comp, "inventory_slot")
    if slot_x ~= x or slot_y ~= y then return false end
    local ability = EntityGetFirstComponentIncludingDisabled(item, "AbilityComponent")
    local wand = ability and ability ~= 0 and ComponentGetValue2(ability, "use_gun_script") and true or false
    return wand == is_wand
end

function player_fns.set_current_slot(slot_data, player_data)
    local entity = player_data.entity
    if not entity or entity == 0 or not EntityGetIsAlive(entity) then return end
    local inventory = EntityGetFirstComponentIncludingDisabled(entity, "Inventory2Component")
    if not inventory or inventory == 0 then return end
    local active = ComponentGetValue2(inventory, "mActiveItem")
    local is_wand, x, y = slot_data[1], slot_data[2], slot_data[3]
    if active and active ~= 0 and EntityGetIsAlive(active) and EntityGetRootEntity(active) == entity
        and slot_matches(active, is_wand, x, y) then return true, active end
    for _, item in ipairs(GameGetAllInventoryItems(entity) or {}) do
        if item ~= 0 and EntityGetIsAlive(item) and slot_matches(item, is_wand, x, y) then
            if item ~= active then np.SetActiveHeldEntity(entity, item, false, false) end
            return true, item
        end
    end
end

-- The reliable cast must not rely on a separately scheduled, disposable
-- player frame for the aiming vector or the selected weapon.
local function finite(n)
    return type(n) == "number" and n == n and math.abs(n) < math.huge
end

function player_fns.valid_cast(msg)
    return ffi.istype(FireWand, msg) and msg.flags <= 7
        and finite(msg.x) and finite(msg.y) and finite(msg.target_x) and finite(msg.target_y)
        and finite(msg.mana) and math.abs(msg.slot_x) <= 4096 and math.abs(msg.slot_y) <= 4096
end

function player_fns.make_fire_data(special_seed, player_data, mana, switched_now)
    local player = player_data.entity
    local wand = player_fns.get_active_held_item(player)

    if wand and wand ~= 0 and EntityGetIsAlive(wand) then
        local controls = EntityGetFirstComponentIncludingDisabled(player, "ControlsComponent")
        if not controls or controls == 0 then return end
        local x, y = EntityGetTransform(wand)
        local nx, ny = ComponentGetValue2(controls, "mAimingVectorNormalized")
        local dx, dy = ComponentGetValue2(controls, "mAimingVector")
        x, y = x + nx * 2, y + ny * 2 - 1
        local slot = player_fns.get_current_slot(player_data)
        local c = FireWand({
            x = x,
            y = y,
            target_x = x + dx,
            target_y = y + dy,
            mana = mana,
            special_seed = tonumber(special_seed),
            player_action_rng = tonumber(GlobalsGetValue("ew_player_action_rng", "0")),
            slot_x = slot and slot[2] or 0,
            slot_y = slot and slot[3] or 0,
            flags = (slot and (slot[1] and 3 or 1) or 0) + (switched_now and 4 or 0),
        })
        GlobalsSetValue("ew_player_action_rng", "0")
        local rng_init = player_data.projectile_rng_init
        player_data.projectile_rng_init = {}
        if player_fns.valid_cast(c) then return { rng_init, c } end
    end
end

return player_fns
