local rpc = net.new_rpc_namespace()

local heart_statue = {}
local transport = dofile_once("mods/quant.ew/files/system/heart_statue/transport.lua")
local pickup_msg = "foxy.ew.heart_pickup.v1"
local pending_throw
local legs = dofile_once("mods/quant.ew/files/system/heart_statue/legs.lua")
local revive_rules = dofile_once("mods/quant.ew/files/system/heart_statue/revive_rules.lua")
local fall_guard = dofile_once("mods/quant.ew/files/system/heart_statue/fall_guard.lua")
local fall_state
local START_RETRY_FRAMES = 30


function heart_statue.on_world_initialized()
    revive_rules.enter_map(dofile_once("mods/quant.ew/files/core/map_scope.lua").tag())
end

function heart_statue.on_biome_ready()
    pending_throw, fall_state = nil, nil
    heart_statue.on_world_initialized()
end

local function alive(e)
    return e~=nil and e~=0 and EntityGetIsAlive(e)
end

local function physics_ready(entity, component)
    if not alive(entity) or not component or component==0 then return false end
    if PhysicsBodyIDGetFromEntity then
        local ok,ids=pcall(PhysicsBodyIDGetFromEntity,entity,component)
        return ok and type(ids)=="table" and #ids>0
    end
    return true
end

-- Manually remove item from the inventory
local function enable_in_world(item)
    if not legs.is_statue(item) then return false end
    local parent=EntityGetParent(item)
    if parent and parent ~= 0 then EntityRemoveFromParent(item) end
    if not alive(item) then return false end
    EntitySetComponentsWithTagEnabled(item, "enabled_in_hand", false)
    EntitySetComponentsWithTagEnabled(item, "enabled_in_inventory", false)
    EntitySetComponentsWithTagEnabled(item, "enabled_in_world", true)
    return true
end

-- Save & Quit serializes the local heart, but its remote carrier is
-- ephemeral. The engine can restore a free entity in the hand pose with
-- both pickup and physics disabled. Fix it before the first polymorph RPC.
function heart_statue.on_local_player_spawn(player)
    if not player or player ~= ctx.my_player or not GameHasFlagRun("ew_flag_notplayer_active") then return end
    local item = player.entity
    if not legs.is_statue(item) or EntityGetRootEntity(item) ~= item then return end
    local pickup = EntityGetFirstComponentIncludingDisabled(item, "ItemComponent")
    if not pickup or pickup == 0 or ComponentGetIsEnabled(pickup) then return end
    local x,y = EntityGetTransform(item)
    if not enable_in_world(item) then return end
    transport.release(item)
    EntityRemoveTag(item, "ew_hs_moving")
    EntitySetTransform(item, x, y, 0, 1, 1)
    GameRemoveFlagRun("ew_flag_heart_picked_up")
    -- This is a forced release, not a throw. Leave any existing receipt
    -- alone and wait for an actual new pickup before accepting a carry.
    print("Foxy EW: restored detached heart after save")
end

local function find_player_cape(entity)
    if not alive(entity) then return end
    local cape
    local player_child_entities = EntityGetAllChildren(entity)
    if player_child_entities ~= nil then
        for _, child_entity in ipairs(player_child_entities) do
            local child_entity_name = alive(child_entity) and EntityGetName(child_entity)
            if child_entity_name == "cape" then
                cape = child_entity
                break
            end
        end
    end

    return cape
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.add_player_cape_for_fun(peer_id)
    local player=ctx.players[peer_id]
    local entity=player and player.entity
    if not legs.is_statue(entity) then return end
    local cape = find_player_cape(entity)

    if cape then
        EntityRemoveFromParent(cape)
        EntityKill(cape)
    end

    local player_cape_sprite_file = "mods/quant.ew/files/system/player/tmp/" .. peer_id .. "_cape.xml"
    local x, y = EntityGetTransform(entity)
    if type(x)~="number" or type(y)~="number" then return end
    local cape2 = EntityLoad(player_cape_sprite_file, x, y)
    if alive(entity) and alive(cape2) then EntityAddChild(entity, cape2) end
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.remove_cape(peer_id)
    local player=ctx.players[peer_id]
    local entity=player and player.entity
    if not legs.is_statue(entity) then return end
    local cape = find_player_cape(entity)

    if cape then
        EntityRemoveFromParent(cape)
        EntityKill(cape)
    end
end

-- Keep the RPC registration in place for compatibility with the existing namespace.
rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.remove_legs(peer_id)
    local player = ctx.players[peer_id]
    if player then
        -- A pickup RPC may be delayed until after a new movement started.
        legs.clear_if_held(player.entity)
    end
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.got_thrown(peer_id, phys_transform)
    local player = ctx.players[peer_id]
    local item = player and player.entity
    if not legs.is_statue(item) or type(phys_transform) ~= "table" then return end
    local sender = ctx.rpc_player_data
    if not sender or sender.dc or not ctx.rpc_peer_id or ctx.rpc_peer_id == peer_id then return end
    local carrier = EntityGetRootEntity(item)
    -- Reliable pickup may precede parenting or outlive a detached inventory
    -- snapshot. Once released, a grounded heart cannot be thrown again.
    local claimed = transport.was_carried_by(item,ctx.rpc_peer_id)
    local attached = carrier and carrier ~= 0 and carrier ~= item and carrier == sender.entity
        and not transport.blocked(item,ctx.rpc_peer_id)
    if not claimed and not attached then return end
    local t = phys_transform
    if type(t.px) ~= "number" or type(t.py) ~= "number" or t.px ~= t.px or t.py ~= t.py
        or math.abs(t.px)>1000000 or math.abs(t.py)>1000000 then return end
    transport.release(item, sender.entity, ctx.rpc_peer_id)
    if not enable_in_world(item) then return end
    legs.clear(item)
    EntityRemoveTag(item, "ew_hs_moving")

    if peer_id == ctx.my_id and ctx.my_player and item == ctx.my_player.entity then
        local running = ctx.my_player.heart_statue_running_data
        if running then running.running_start_frame = GameGetFrameNum() + 180 end
        -- Wire coordinates are game pixels, never raw native Box2D units.
        fall_state=nil -- A genuine carrier throw starts a new physical trajectory.
        EntitySetTransform(item, t.px, t.py, t.pr or 0)
        pending_throw = {item = item, transform = t, deadline = GameGetFrameNum() + 30}
        revive_rules.arm(item, t.px, t.py, true)
    end
end

local function sync_inventory()
    if not ctx.my_player or not alive(ctx.my_player.entity) then return end
    local quick, spells = player_fns.serialize_items(ctx.my_player)
    if quick ~= nil then net.send_player_inventory(quick, spells) end
end

util.add_cross_call("ew_heart_statue_throw", function(item, xi, yi, xf, yf)
    local player = player_fns.get_player_data_by_local_entity_id(item)
    if not player or not legs.is_statue(item) then return end
    -- Only the actual carrier reports a throw; remote inventory replicas may
    -- execute engine callbacks too and must not supply a second impulse.
    if player.peer_id == ctx.my_id then return end
    local phys = EntityGetFirstComponentIncludingDisabled(item, "PhysicsBodyComponent")
    local ok, px, py, pr, pvx, pvy, pvr
    if physics_ready(item,phys) then
        ok, px, py, pr, pvx, pvy, pvr = pcall(np.PhysBodyGetTransform, phys)
        if ok and type(px) == "number" and type(py) == "number" then
            px,py = PhysicsPosToGamePos(px,py)
        else ok=false end
    end
    local aim_distance = (type(xi)=="number" and type(yi)=="number" and type(xf)=="number" and type(yf)=="number")
        and ((xf-xi)^2+(yf-yi)^2) or 0
    if not ok or not px or not py or (type(xi)=="number" and type(yi)=="number"
        and (px-xi)^2+(py-yi)^2>96^2)
        or (aim_distance>25 and math.abs(pvx or 0)+math.abs(pvy or 0)<0.001) then
        px, py, pr = EntityGetTransform(item)
        if type(xi) == "number" and type(yi) == "number" then px, py = xi, yi end
        if type(px)~="number" or type(py)~="number" then return end
        local dx, dy = (xf or px) - px, (yf or py) - py
        local mag = math.max(1, math.sqrt(dx * dx + dy * dy))
        if GameVecToPhysicsVec then
            pvx,pvy=GameVecToPhysicsVec(dx * 150 / mag,dy * 150 / mag)
        else
            local zpx,zpy = GamePosToPhysicsPos(0,0)
            pvx,pvy = GamePosToPhysicsPos(dx * 150 / mag,dy * 150 / mag)
            pvx,pvy=pvx-zpx,pvy-zpy
        end
        pvr=0
    end
    rpc.got_thrown(player.peer_id, {px = px, py = py, pr = pr or 0, pvx = pvx or 0, pvy = pvy or 0, pvr = pvr or 0})
    rpc.add_player_cape_for_fun(player.peer_id)
    -- Serialize once the native inventory has completed this drop.
    async(function()
        wait(1)
        sync_inventory()
    end)
end)

net.net_handling.mod[pickup_msg] = function(carrier, peer)
    -- dc already dropped this carrier's hearts. An older pickup must not
    -- recreate the claim or cancel the owner's in-flight revival.
    if carrier == peer or carrier == ctx.my_id
        or (ctx.foxy_await_welcome and ctx.foxy_await_welcome[carrier]) then return end
    local sender = ctx.players[carrier]
    if not sender or sender.peer_id ~= carrier or sender.dc or not alive(sender.entity)
        or EntityHasTag(sender.entity, "ew_notplayer") or legs.is_statue(sender.entity) then return end
    -- Genuine reliable pickups can precede inventory parenting.
    local p = ctx.players[peer]
    if p and not p.dc and p.peer_id == peer and legs.is_statue(p.entity) then
        transport.picked(p.entity, carrier)
        revive_rules.disarm(p.entity)
        if pending_throw and pending_throw.item == p.entity then pending_throw = nil end
        if ctx.my_player and ctx.my_player.entity==p.entity then fall_state=nil end
    end
end

util.add_cross_call("ew_heart_statue_pickup", function(item, picker)
    -- A replica's engine callback must not announce us as the carrier.
    if not ctx.my_player or picker ~= ctx.my_player.entity or not alive(picker)
        or EntityHasTag(picker, "ew_notplayer") or legs.is_statue(picker) then return end
    local player = item and player_fns.get_player_data_by_local_entity_id(item)
    if player and player.entity == item and not player.dc and player.peer_id ~= ctx.my_id
        and legs.is_statue(item) then
        local peer_id = player.peer_id
        transport.picked(item, ctx.my_id)
        net.send(pickup_msg, peer_id, true)
        rpc.remove_cape(peer_id)
        rpc.disable_running(peer_id)

        legs.clear(item)
        rpc.remove_legs(peer_id)
    end

    sync_inventory()
end)

rpc.opts_reliable()
function rpc.ensure_held(peer_id)
    if not ctx.my_player or not alive(ctx.my_player.entity)
        or peer_id ~= ctx.my_player.peer_id or not ctx.rpc_player_data
        or not legs.is_statue(ctx.rpc_player_data.entity)
        or transport.blocked(ctx.rpc_player_data.entity, ctx.my_id) then
        return
    end
    local ent = ctx.my_player.entity
    local inv
    for _, child in ipairs(EntityGetAllChildren(ent) or {}) do
        if alive(child) and EntityGetName(child) == "inventory_quick" then
            inv = child
            break
        end
    end
    if inv == nil then
        return
    end
    local has_player = false
    for _, child in ipairs(EntityGetAllChildren(inv) or {}) do
        local player = player_fns.get_player_data_by_local_entity_id(child)
        if player ~= nil and player.peer_id == ctx.rpc_player_data.peer_id then
            has_player = true
        end
    end
    if not has_player and alive(inv) and legs.is_statue(ctx.rpc_player_data.entity) then
        EntityAddChild(inv, ctx.rpc_player_data.entity)
    end
    legs.clear_if_held(ctx.rpc_player_data.entity)
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.start_movement(peer_id)
    if ctx.proxy_opt.local_health_alternate_dont_run or ctx.rpc_peer_id ~= peer_id then
        return
    end

    local player = ctx.rpc_player_data
    if not player or not legs.is_statue(player.entity) or EntityHasTag(player.entity, "ew_hs_moving") then return end
    -- The owner has already started its own legs before broadcasting.
    -- The local echo must not replace the animator and schedule a second set.
    if player == ctx.my_player or legs.start(player.entity) then
        EntityAddTag(player.entity, "ew_hs_moving")
    end
end

local function spawn_pedestal(x, y)
    LoadPixelScene(
        "mods/quant.ew/files/system/heart_statue/heart_statue_pedestal.png",
        "mods/quant.ew/files/system/heart_statue/heart_statue_pedestal_visual.png",
        x - 8,
        y - 9,
        "",
        true,
        true
    )
end

rpc.opts_reliable()
function rpc.spawn_pedestal(x, y)
    async(function ()
        --delay is here to hopefully avoid not having a texture
        wait(10)
        spawn_pedestal(x, y)
    end)
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.disable_running(peer_id)
    local player=ctx.players[peer_id]
    local entity_id=player and player.entity
    if legs.is_statue(entity_id) then EntityRemoveTag(entity_id, "ew_hs_moving") end
end

util.add_cross_call("ew_heart_statue_spawn_pedestal", function(entity_id)
    if not legs.is_statue(entity_id) then return end
    local owner=player_fns.get_player_data_by_local_entity_id(entity_id)
    if not owner or not ctx.my_player then return end
    local x, y = EntityGetTransform(entity_id)
    local owner_peer_id = owner.peer_id
    if ctx.my_player.peer_id == ctx.host_id then
        spawn_pedestal(x, y)
        rpc.spawn_pedestal(x, y)
    end

    if owner_peer_id == ctx.my_player.peer_id then
        rpc.disable_running(owner_peer_id)
        rpc.add_player_cape_for_fun(owner_peer_id)
        if not ctx.my_player.heart_statue_running_data then
            ctx.my_player.heart_statue_running_data = {
                last_movement_dir = 1,
                last_x = 0,
                last_y = 0,
                dist_accum = 0,
                frames_little_change = 0,
                running_start_frame = GameGetFrameNum() + 180
            }
        end
    end
end)

local function get_closest_real_player(entity_id)
    local x, y = EntityGetTransform(entity_id)
    local players = EntityGetWithTag("ew_peer") or {}
    local closest_player
    local min_dist = 999999

    for _, p_id in ipairs(players) do
        if alive(p_id) and not EntityHasTag(p_id, "polymorphed_player") then
            local px, py = EntityGetTransform(p_id)
            if px and py and x and y then
                local dist = ((px - x) ^ 2 + (py - y) ^ 2)
                if dist < min_dist then
                    min_dist = dist
                    closest_player = p_id
                end
            end
        end
    end

    return closest_player
end

local function run_away_from_player(data, entity_id)
    local dist_accum = data.dist_accum
    local frames_little_change = data.frames_little_change

    local ik_animator = EntityGetFirstComponent(entity_id, "IKLimbsAnimatorComponent")
    local any_leg_attached = false
    if ik_animator and ik_animator~=0 then
        any_leg_attached = ComponentGetValue2(ik_animator, "mHasGroundAttachmentOnAnyLeg")
    end

    local velocity_comp = EntityGetFirstComponent(entity_id, "VelocityComponent")
    local vel_x, vel_y = 0, 0
    if velocity_comp and velocity_comp~=0 then
        vel_x, vel_y = ComponentGetValue2(velocity_comp, "mVelocity")
        vel_x,vel_y=vel_x or 0,vel_y or 0
    end

    local x, y, rot = EntityGetTransform(entity_id)
    if not x or not y then return end
    rot=rot or 0
    local force_magnitude_x, force_magnitude_y = 0, 0
    local px, py
    local dx, dy
    local prob_mult = 1.0
    local dist = math.abs((data.last_x - x) + (data.last_y - y))
    local max_vel_diff_x = math.max(0, 75 - math.abs(vel_x))
    local max_vel_diff_y = math.max(0, 75 - math.abs(vel_y))

    if dist < 0.25 then
        dist_accum = dist_accum + dist
        frames_little_change = frames_little_change + 1
    else
        frames_little_change = 0
        dist_accum = 0
    end

    if frames_little_change > 0 then
        local avg = dist_accum / frames_little_change
        prob_mult = avg < 0.1 and frames_little_change or 0
    end

    data.dist_accum = dist_accum
    data.frames_little_change = frames_little_change

    local rand_val = ProceduralRandomf(GameGetFrameNum(), (x / 2) + (y / 2))
    local base_prob = (1.0 * prob_mult) / 500
    base_prob = base_prob > 1.0 and 1.0 or base_prob
    if rand_val < base_prob then
        data.last_movement_dir = (rand_val < (base_prob / 2)) and 1 or -1
    end

    local closest_player = get_closest_real_player(entity_id)
    if closest_player then
        px, py = EntityGetTransform(closest_player)
        force_magnitude_x = max_vel_diff_x * 1.5
        force_magnitude_y = max_vel_diff_y * 1.5
    end

    if px then
        dx = x - px
        dy = y - py
        dist = math.sqrt(dx*dx + dy*dy)
        dy = dy / 4
    end

    if (not closest_player) or (dist > 100) or (not px) then
        px = data.last_movement_dir + x
        py = y
        dx = x - px
        dy = y - py
        dist = math.sqrt(dx*dx + dy*dy)
        force_magnitude_x = max_vel_diff_x
        force_magnitude_y = max_vel_diff_y
    end

    if not any_leg_attached then
        PhysicsApplyForce(entity_id, 0, 15)
        force_magnitude_x = force_magnitude_x * 0.15
        force_magnitude_y = force_magnitude_y * 0.15
    end
    if not dist or dist<0.001 then return end
    local fx = (dx / dist) * force_magnitude_x
    local fy = (dy / dist) * force_magnitude_y
    fy = (fy < 4) and (fy - 11) or fy
    PhysicsApplyForce(entity_id, fx, fy)
    PhysicsApplyTorque(entity_id, (rot) * -10)

    data.last_x = x
    data.last_y = y
end

local function terrain_ready(x,y)
    if not DoesWorldExistAt then return nil end
    local ok,res=pcall(DoesWorldExistAt,math.floor(x-8),math.floor(y-8),math.ceil(x+8),math.ceil(y+16))
    if ok and type(res)=="boolean" then return res end
end

-- local_health runs before this frame's fall correction. Never create
-- the ghost at the uncorrected position while the terrain is held. This
-- query does not advance sampling, consume a throw or restart the clock.
function ctx.foxy_heart_transition_ready(item)
    if fall_state and fall_state.item==item and fall_state.hold then return false end
    local x,y=EntityGetTransform(item)
    return x~=nil and y~=nil and terrain_ready(x,y)~=false
end

local function swept_terrain_ready(x0,y0,x,y)
    if not DoesWorldExistAt then return nil end
    local n=math.max(1,math.ceil(math.max(math.abs(x-x0),math.abs(y-y0))/48))
    if n>16 then return nil end -- do not infer missing terrain from an enormous discontinuity
    for i=1,n do
        local ax,ay=x0+(x-x0)*(i-1)/n,y0+(y-y0)*(i-1)/n
        local bx,by=x0+(x-x0)*i/n,y0+(y-y0)*i/n
        local ok,res=pcall(DoesWorldExistAt,math.floor(math.min(ax,bx)-3),math.floor(math.min(ay,by)-3),
            math.ceil(math.max(ax,bx)+3),math.ceil(math.max(ay,by)+3))
        if not ok or type(res)~="boolean" then return nil end
        if not res then return false end
    end
    return true
end

local function swept_solid(x0,y0,x,y)
    if not RaytracePlatforms then return nil end
    local ok,hit=pcall(RaytracePlatforms,x0,y0,x,y)
    if ok and type(hit)=="boolean" then return hit end
end

local function stabilize_heart(item)
    if not legs.is_statue(item) then fall_state=nil; return false end
    local root=EntityGetRootEntity(item)
    local held=root~=item
    if not held and transport.was_carried_by then
        for peer,player in pairs(ctx.players) do
            if not player.dc and alive(player.entity) and transport.was_carried_by(item,peer) then held=true;break end
        end
    end
    local x,y=EntityGetTransform(item)
    local correction,reason,new_fix,repeat_count
    fall_state,correction,reason,new_fix,repeat_count=fall_guard.step(fall_state,item,x,y,held,terrain_ready,swept_terrain_ready,swept_solid)
    if not correction then return false end
    if new_fix then
        -- Never treat a safety correction as a swept hit/throw to a revival point.
        -- The normal unheld ghost timer is untouched and continues to run.
        if pending_throw and pending_throw.item==item then pending_throw=nil end
        revive_rules.disarm(item)
        if not repeat_count or repeat_count==0 then
            print("EW heart recovery: "..reason)
        elseif repeat_count==1 or repeat_count==3 then
            print("EW heart recovery: "..reason.." (waiting for stable terrain; retry "..tostring(repeat_count)..")")
        end
    end
    if not legs.is_statue(item) or EntityGetRootEntity(item)~=item then fall_state=nil;return false end
    local phys=EntityGetFirstComponentIncludingDisabled(item,"PhysicsBodyComponent")
    local px,py=GamePosToPhysicsPos(correction.x,correction.y)
    if physics_ready(item,phys) then
        pcall(np.PhysBodySetTransform,phys,px,py,0,0,0,0)
    end
    EntitySetTransform(item,correction.x,correction.y,0)
    local vel=EntityGetFirstComponentIncludingDisabled(item,"VelocityComponent")
    if vel and vel~=0 then ComponentSetValue2(vel,"mVelocity",0,0) end
    return true
end

function heart_statue.on_world_update()
    local p = pending_throw
    if p then
        local item = p.item
        if not ctx.my_player or ctx.my_player.entity~=item or not legs.is_statue(item)
            or EntityGetRootEntity(item) ~= item or GameGetFrameNum() > p.deadline then
            pending_throw = nil
            if not ctx.my_player or ctx.my_player.entity~=item or not legs.is_statue(item) then revive_rules.disarm(item) end
        else
            local phys = EntityGetFirstComponentIncludingDisabled(item, "PhysicsBodyComponent")
            if physics_ready(item,phys) then
                local t = p.transform
                local px,py=GamePosToPhysicsPos(t.px,t.py)
                local ok=pcall(np.PhysBodySetTransform,phys,px,py,t.pr or 0,t.pvx or 0,t.pvy or 0,t.pvr or 0)
                if ok then pending_throw = nil end
            end
        end
    end
    -- Recover on every client even if pickup arrived before inventory parenting.
    if GameGetFrameNum() % 10 == 3 then
        for _, player in pairs(ctx.players) do
            legs.clear_if_held(player.entity)
        end
    end

    local entity_id = ctx.my_player and ctx.my_player.entity
    if not legs.is_statue(entity_id) then
        fall_state=nil
        return
    end
    if stabilize_heart(entity_id) then return end

    -- Ensure polymorph is always enabled
    local effect
    for _, child in ipairs(EntityGetAllChildren(entity_id) or {}) do
        local com = alive(child) and EntityGetFirstComponentIncludingDisabled(child, "GameEffectComponent")
        if com and com~=0 then
            local effect_name = ComponentGetValue2(com, "effect")
            if
                effect_name == "POLYMORPH"
                or effect_name == "POLYMORPH_RANDOM"
                or effect_name == "POLYMORPH_CESSATION"
                or effect_name == "POLYMORPH_UNSTABLE"
            then
                effect = com
                break
            end
        end
    end
    local root = EntityGetRootEntity(entity_id)
    if effect ~= nil then
        EntitySetComponentIsEnabled(entity_id, effect, root == entity_id)
    end

    local data = player_fns.get_player_data_by_local_entity_id(root)
    local running_data = ctx.my_player.heart_statue_running_data

    if root ~= entity_id then
        if GameGetFrameNum() % 60 == 53 then
            rpc.remove_cape(ctx.my_player.peer_id)
            rpc.disable_running(ctx.my_player.peer_id)

            if data ~= nil then
                rpc.ensure_held(data.peer_id)
            end
        end
    elseif running_data and not ctx.proxy_opt.local_health_alternate_dont_run then
        if EntityHasTag(entity_id, "ew_hs_moving") then
            run_away_from_player(running_data, entity_id)
        elseif GameGetFrameNum() >= running_data.running_start_frame then
            -- A pickup can race this attempt. Retry locally and keep a
            -- rejected start out of the reliable stream altogether.
            running_data.running_start_frame = GameGetFrameNum() + START_RETRY_FRAMES
            if legs.start(entity_id) then rpc.start_movement(ctx.my_player.peer_id) end
        end
    end
end

return heart_statue
