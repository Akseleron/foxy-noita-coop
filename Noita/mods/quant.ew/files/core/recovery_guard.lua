-- Run after network dispatch, before local input is serialized and simulated.
-- Only this module owns the tags below. Their presence, unlike a cached
-- component ID, survives a restored body and a reload of the Lua state.
local locked = {
    "ItemPickUpperComponent", "PhysicsPickUpComponent", "TelekinesisComponent",
    "InventoryGuiComponent", "KickComponent",
}
local function paused(kind, pending)
    if not pending then return false end
    if kind == "KickComponent" then return pending.Kick end
    if kind == "InventoryGuiComponent" then return pending.Inventory end
    if kind == "TelekinesisComponent" then return pending.Kick or pending.Throw or pending.Interact end
    return pending.Interact
end
local actions = {
    "Fire", "Fire2", "Kick", "Action", "Throw", "Interact",
    "Left", "Right", "Up", "Down", "Jump", "Fly", "Run", "Dig", "Eat",
    "Inventory", "LeftClick", "RightClick", "ChangeItemL", "ChangeItemR",
    "DropItem", "HolsterItem", "TransformLeft", "TransformRight", "TransformUp", "TransformDown",
}
local firing = { "Fire", "Fire2" }
local marker = "ew_foxy_pickup_paused" -- also unlock older picker-only saves
local shield = "ew_foxy_recovery_damage"
local script = "mods/quant.ew/files/core/recovery_damage.lua"
local previous

local function alive(e)
    return e and e ~= 0 and EntityGetIsAlive(e)
end

-- A guest may Save & Quit during protection and Continue after the
-- proxy has already rejoined. Lua locals reset, but the body's tags
-- survive. A second save can retain only the last held action's tag.
local function has_saved_lock(e)
    local c = EntityGetFirstComponentIncludingDisabled(e, "ControlsComponent", marker)
    if c and c ~= 0 then return true end
    for _, kind in ipairs(locked) do
        c = EntityGetFirstComponentIncludingDisabled(e, kind, marker)
        if c and c ~= 0 then return true end
    end
    return false
end

local function lock_components(e, block, pending)
    -- Native platforming requires both components to stay attached and
    -- active. Gate the same input property the game's chat uses.
    local controls = EntityGetFirstComponentIncludingDisabled(e, "ControlsComponent")
    if controls and controls ~= 0 then
        if block then
            if ComponentGetValue2(controls, "enabled") then
                ComponentAddTag(controls, marker)
                ComponentSetValue2(controls, "enabled", false)
                if ctx.recovery_footing then util.tpcall(ctx.recovery_footing.mark, e, controls) end
            end
        elseif ComponentHasTag(controls, marker) then
            if not (ctx.is_texting and ctx.my_player and e == ctx.my_player.entity) then
                ComponentSetValue2(controls, "enabled", true)
            end
            ComponentRemoveTag(controls, marker)
            if ctx.recovery_footing then util.tpcall(ctx.recovery_footing.clear, controls) end
        end
    end
    for _, kind in ipairs(locked) do
        for _, c in ipairs(EntityGetComponentIncludingDisabled(e, kind) or {}) do
            if block or paused(kind, pending) then
                if ComponentGetIsEnabled(c) then
                    ComponentAddTag(c, marker)
                    EntitySetComponentIsEnabled(e, c, false)
                end
            elseif ComponentHasTag(c, marker) then
                -- Chat owns the GUI while typing. Its own close path restores it.
                if not (kind == "InventoryGuiComponent" and ctx.is_texting
                    and ctx.my_player and e == ctx.my_player.entity) then
                    EntitySetComponentIsEnabled(e, c, true)
                end
                ComponentRemoveTag(c, marker)
            end
        end
    end
end

local function disarm()
    -- A freshly loaded save may contain a lease from this very frame.
    if ctx.recovery_guard_protected ~= false then
        local world = GameGetWorldStateEntity()
        if not world or world == 0 then
            ctx.recovery_guard_protected = nil -- clear persisted state when the world arrives
            return
        end
        GlobalsSetValue(shield, "")
    end
    ctx.recovery_guard_protected = false
end

local function release(e, pending)
    if not alive(e) then return end
    lock_components(e, false, pending)
    for _, c in ipairs(EntityGetComponentIncludingDisabled(e, "LuaComponent", shield) or {}) do
        if ComponentGetValue2(c, "script_damage_about_to_be_received") == script then
            EntityRemoveComponent(e, c)
        end
    end
end

local function arm(e, frame)
    -- Keep native damage, death handlers and HP intact. The separate Lua
    -- context must find a current, body-specific lease on every local hit.
    local dm = EntityGetFirstComponentIncludingDisabled(e, "DamageModelComponent")
    if not dm or dm == 0 or not ComponentGetIsEnabled(dm) then return end
    local c = EntityGetFirstComponentIncludingDisabled(e, "LuaComponent", shield)
    if not c or c == 0 then
        c = EntityAddComponent2(e, "LuaComponent", {
            _tags = shield, execute_every_n_frame = -1,
            script_damage_about_to_be_received = script,
        })
    end
    if c and c ~= 0 and ComponentGetIsEnabled(c)
        and ComponentGetValue2(c, "script_damage_about_to_be_received") == script then
        local lease = tostring(e) .. ":" .. tostring(frame)
        GlobalsSetValue(shield, lease)
        ctx.recovery_guard_protected = GlobalsGetValue(shield, "") == lease
    end
end

local function wall_time()
    if GameGetRealWorldTimeSinceStarted then
        local ok, t = pcall(GameGetRealWorldTimeSinceStarted)
        if ok and type(t) == "number" and t >= 0 and t < math.huge then return t end
    end
end

local function should_block(e, phase)
    -- Only a previously identified EW save can enter this branch. No
    -- invented peer, player_data or host role while the socket is closed.
    if phase == "unattached" then
        return not ctx.ready and ctx.my_id == nil and net.connect_failed and not net.connection_lost
            and not ctx.run_ended and alive(e) and EntityHasTag(e, "player_unit")
            and not EntityHasTag(e, "ew_client") and not EntityHasTag(e, "ew_notplayer")
            and not EntityHasTag(e, "heart_statue")
            and not GameHasFlagRun("ending_game_completed") and not GameHasFlagRun("ew_kill_player")
    end
    if phase == "release" or not ctx.ready or ctx.run_ended or ctx.is_host or not ctx.proxy_opt
        -- A terminal bridge may have lost the first recovery flag. The
        -- caller has checked the admitted guest and the exact original body.
        or (phase ~= "detached" and not ctx.proxy_opt.foxy_recovering and not ctx.recovery_guard_active)
        or not alive(e) or EntityHasTag(e, "ew_client") or EntityHasTag(e, "heart_statue")
        or EntityHasTag(e, "ew_notplayer") then return false end
    if ctx.proxy_opt.foxy_recovering or phase == "detached" then
        ctx.recovery_guard_until, ctx.recovery_guard_until_time = nil, nil
        return true
    end
    if not ctx.recovery_guard_active or ctx.recovery_guard_body ~= e then return false end
    -- Count one second from the first confirmed recovery. A slow guest
    -- must not spend twelve seconds locked at five frames per second.
    local frame, now = GameGetFrameNum(), wall_time()
    if not ctx.recovery_guard_until then
        ctx.recovery_guard_until = frame + 60
        ctx.recovery_guard_until_time = now and now + 1
    end
    local limit = ctx.recovery_guard_until_time
    return frame < ctx.recovery_guard_until and frame >= ctx.recovery_guard_until - 60
        and (not limit or not now or (now < limit and now >= limit - 1))
end

-- Native firing can run after ControlsComponent has been repopulated.
-- Give every carried ability a two-frame floor, including a wand selected
-- during this tick. Never shorten a spell's real delay or reset reload.
-- A dropped item or a changed body needs no unlock or retained item ID.
local function defer_abilities(entity, frame)
    for _, item in ipairs(GameGetAllInventoryItems(entity) or {}) do
        local ability = EntityGetFirstComponentIncludingDisabled(item, "AbilityComponent")
        if ability and ability ~= 0 then
            local ready = ComponentGetValue2(ability, "mNextFrameUsable")
            if ready and ready < frame + 2 then
                ComponentSetValue2(ability, "mNextFrameUsable", frame + 2)
            end
        end
    end
end

local function clear_trigger()
    ctx.recovery_held_primary, ctx.recovery_trigger = nil, nil
end

-- During protection ControlsComponent is silent, including remapped
-- keys and gamepads. Give Noita one native poll after enabling controls.
-- A fire action already down on that poll must go idle before reuse.
-- Do not read arbitrary keyboard keys or extend the damage lease.
local function hold_trigger(e, block, old)
    local primary, probe = ctx.recovery_held_primary, ctx.recovery_trigger
    if block then
        ctx.recovery_trigger = nil
        ctx.recovery_held_primary = InputIsMouseButtonDown and InputIsMouseButtonDown(1) and e or nil
        return
    end
    if not (old or probe or primary) then return end
    if (old and old ~= e) or (probe and probe.body ~= e) or (primary and primary ~= e)
        or not ctx.ready or ctx.is_host or ctx.run_ended or not alive(e)
        or EntityHasTag(e, "ew_client") or EntityHasTag(e, "heart_statue") or EntityHasTag(e, "ew_notplayer") then
        return clear_trigger()
    end
    if primary and not ctx.is_texting and InputIsMouseButtonJustDown and InputIsMouseButtonJustDown(1) then
        -- A fresh mouse edge can follow release between two native polls.
        return clear_trigger()
    end
    if primary and not InputIsMouseButtonDown(1) then ctx.recovery_held_primary = nil end
    local frame = GameGetFrameNum()
    if old then
        ctx.recovery_trigger = { body = e, initial = frame }
        return true
    end
    if not probe or frame == probe.initial then return end
    local c = EntityGetFirstComponentIncludingDisabled(e, "ControlsComponent")
    if not c or c == 0 then return clear_trigger() end
    -- Chat can span the unlock. A disabled component returns false even
    -- for a held button. Wait for one *enabled* native poll in that case.
    if ctx.is_texting then
        probe.chat = true
        return true
    end
    if not ComponentGetValue2(c, "enabled") then return clear_trigger() end
    if probe.chat then
        probe.chat = nil
        return true
    end
    if ComponentGetValue2(c, "mButtonDownFire") or ComponentGetValue2(c, "mButtonDownFire2") then
        probe.held = true
        return true
    end
    ctx.recovery_trigger = nil
end

-- The first native poll happens between pre/post update. Re-enable
-- movement on time, but leave the corresponding consumers tagged for that
-- one poll. Then each action returns independently when it has gone idle.
-- The native down bits must stay intact between polls: forcing them to
-- false can create a new edge every frame. Filter the wire separately.
local guarded_actions = { "Kick", "Interact", "Throw", "Inventory", "Action", "DropItem" }
local function poll_actions(e, old, phase)
    local p = ctx.recovery_actions
    if not old and not p then return end
    if phase == "release" or (old and old ~= e) or (p and p.body ~= e)
        or not ctx.ready or ctx.is_host or ctx.run_ended or not alive(e)
        or EntityHasTag(e, "ew_client") or EntityHasTag(e, "heart_statue")
        or EntityHasTag(e, "ew_notplayer") then return end
    local frame = GameGetFrameNum()
    if old then
        p = { body=e, initial=frame, chat=ctx.is_texting }
        for _, name in ipairs(guarded_actions) do p[name]=true end
        return p
    end
    if frame == p.initial then return p end
    if ctx.is_texting then p.chat=true; return p end
    local c = EntityGetFirstComponentIncludingDisabled(e, "ControlsComponent")
    if not c or c == 0 or not ComponentGetValue2(c, "enabled") then return end
    if p.chat then p.chat=nil; return p end
    local active
    for _, name in ipairs(guarded_actions) do
        if p[name] then
            if ComponentGetValue2(c, "mButtonDown"..name) then
                active = true
                -- A potion starts a delayed throw before its ability is
                -- usable. Cancel only a newly queued throw of the held item.
                if name == "Throw" then
                    local inv = EntityGetFirstComponentIncludingDisabled(e, "Inventory2Component")
                    if inv and inv ~= 0 then
                        local item = ComponentGetValue2(inv, "mThrowItem")
                        if item and item ~= 0 and item == ComponentGetValue2(inv, "mActiveItem")
                            and ComponentGetValue2(c, "mButtonFrameThrow") >= p.initial then
                            ComponentSetValue2(inv, "mThrowItem", 0)
                        end
                    end
                end
                local key = "mButtonFrame"..name
                local when = ComponentGetValue2(c, key)
                if when and when > 0 then ComponentSetValue2(c, key, 0) end
            else
                p[name] = nil
            end
        end
    end
    if active then p.held=true; return p end
end

return function(phase, saved_body)
    -- An RPC replay (including shared HP, PvP or a terminal kill) takes
    -- precedence over the local environmental shield.
    disarm()
    if phase == "network" then return end
    local entity = (phase == "unattached" and saved_body) or (ctx.my_player and ctx.my_player.entity)
    local old = ctx.recovery_guard_body
    local block = should_block(entity, phase)
    if old and old ~= entity then release(old) end
    local pending = ctx.recovery_actions
    if pending and pending.body ~= entity and pending.body ~= old then release(pending.body) end
    if block then
        ctx.recovery_actions = nil
    else
        if not old and not pending and entity ~= previous and phase ~= "release"
            and ctx.ready and not ctx.is_host and not ctx.run_ended and alive(entity)
            and has_saved_lock(entity) then
            -- Rearm once without granting a fresh damage lease.
            old = entity
        end
        ctx.recovery_actions = poll_actions(entity, old, phase)
        if old == entity or entity ~= previous or pending then release(entity, ctx.recovery_actions) end
        ctx.recovery_guard_until, ctx.recovery_guard_until_time = nil, nil
    end
    previous = entity
    if old and old == entity and not block and not alive(entity) then previous = nil end
    ctx.recovery_guard_active = block
    ctx.recovery_guard_body = block and entity or nil
    if phase == "release" then
        clear_trigger()
        return
    end
    local held = hold_trigger(entity, block, old)

    -- A HUD click can outlive the button when a command is pending.
    -- Do not disable pickup, interaction or movement for a UI gesture.
    local hud_press
    if phase ~= "seal" and phase ~= "detached" and phase ~= "unattached" then
        hud_press = (ctx.hud_press or ctx.hud_panel_frame) and ctx.hud.pressed()
        ctx.hud_panel_frame = nil
    end
    if not (block or hud_press or held or ctx.recovery_held_primary) or not alive(entity) then return end
    local frame = GameGetFrameNum()
    if block then
        lock_components(entity, true)
        arm(entity, frame)
    end
    defer_abilities(entity, frame)
    local controls = EntityGetFirstComponentIncludingDisabled(entity, "ControlsComponent")
    if not controls or controls == 0 then return end
    for _, action in ipairs(block and actions or firing) do
        local down = "mButtonDown" .. action
        local started = "mButtonFrame" .. action
        if ComponentGetValue2(controls, down) then ComponentSetValue2(controls, down, false) end
        local when = ComponentGetValue2(controls, started)
        if type(when) == "number" and when >= frame - 1 then
            ComponentSetValue2(controls, started, frame - 2)
        end
    end
end
