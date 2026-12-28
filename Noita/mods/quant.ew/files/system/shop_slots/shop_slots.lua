local M = {}
local anchor = dofile_once("mods/quant.ew/files/system/shop_slots/anchor.lua")
local local_state = {}
local scan_period = 8
local support_ticks = 7
local range = 560
local root = "mods/quant.ew/files/system/shop_slots/"
ModLuaFileAppend("data/scripts/biomes/temple_altar.lua", root .. "append.lua")
ModLuaFileAppend("data/scripts/items/shop_effect.lua", root .. "purchase.lua")

local function anchor_info(entity)
    local meta, native_hold
    for _, comp in ipairs(EntityGetComponentIncludingDisabled(entity, "VariableStorageComponent") or {}) do
        local name = ComponentGetValue2(comp, "name")
        if name == "foxy_ew_shop_slot" then
            meta = comp
        elseif name == "ew_no_ground" then
            native_hold = true
        end
    end
    return meta, native_hold
end

local function release(entity, state, native_hold)
    if state.disabled ~= nil then
        if not native_hold then
            local physics = EntityGetFirstComponentIncludingDisabled(entity, "SimplePhysicsComponent")
            if physics ~= nil and physics == state.disabled then
                EntitySetComponentIsEnabled(entity, physics, true)
            end
        end
        state.disabled = nil
    end
end

local function recover(entity, ax, ay)
    local px, py, r = EntityGetTransform(entity)
    if math.abs(px - ax) > 4 or py > ay + 13 or py < ay - 6 then
        EntitySetTransform(entity, ax, ay, r)
        local vel = EntityGetFirstComponentIncludingDisabled(entity, "VelocityComponent")
        if vel ~= nil then
            ComponentSetValue2(vel, "mVelocity", 0, 0)
        end
    end
end

local function update(entity, tick)
    if EntityHasTag(entity, "ew_foxy_personal_item") then
        -- v4.6 saves may contain already displaced paid stock; pin it at
        -- the known slot. New stock is pinned immediately by the generator.
        local meta = anchor_info(entity)
        local v, x, y
        if meta then
            v = ComponentGetValue2(meta, "value_string")
            if type(v)=="string" then x,y=v:match("^([^:]+):([^:]+)$") end
        else
            for _, c in ipairs(EntityGetComponentIncludingDisabled(entity, "VariableStorageComponent") or {}) do
                if ComponentGetValue2(c, "name") == "foxy_ew_personal_shop_slot" then
                    v = ComponentGetValue2(c, "value_string")
                    if type(v)=="string" then x,y=v:match("^(-?%d+%.%d+)_(-?%d+%.%d+)$") end
                    break
                end
            end
        end
        if tonumber(x) and tonumber(y) then anchor.attach(entity, tonumber(x), tonumber(y)) end
        return
    end
    local state = local_state[entity]
    if state ~= nil and state.retired then
        return
    end
    local meta, native_hold = anchor_info(entity)
    if meta == nil then
        if state ~= nil then
            release(entity, state, native_hold)
            local_state[entity] = nil
        end
        return
    end
    -- A replica creates this variable without the tag, so restore it for
    -- subsequent transfers of authority. Existing native sync keeps its value.
    if type(ComponentHasTag) == "function" and type(ComponentAddTag) == "function"
        and not ComponentHasTag(meta, "ew_synced_var") then
        ComponentAddTag(meta, "ew_synced_var")
    end
    if state == nil then
        state = { stable = 0 }
        local_state[entity] = state
    end
    state.tick = tick

    -- Use the enabled price; a purchase normally disables shop_cost and
    -- leaves its components present. Root identity also excludes inventory.
    if EntityGetRootEntity(entity) ~= entity then
        -- Noita restores enabled_in_world on a dropped item. Never wake a
        -- physics component while the card/wand sits inside an inventory.
        state.disabled = nil
        state.retired = true
        return
    end
    local cost = EntityGetFirstComponent(entity, "ItemCostComponent", "shop_cost")
    if cost == nil or (ComponentGetValue2(cost, "cost") or 0) <= 0 then
        release(entity, state, native_hold)
        -- A new remote item can receive its marker before its active price.
        -- Only retire on a lost price if we actually observed it for sale.
        state.retired = state.was_shop
        return
    end
    state.was_shop = true

    local slot = ComponentGetValue2(meta, "value_string")
    local sx, sy
    if slot ~= nil then
        sx, sy = slot:match("^([^:]+):([^:]+)$")
    end
    local ax, ay = tonumber(sx), tonumber(sy)
    if ax == nil or ay == nil or ax ~= ax or ay ~= ay or math.abs(ax) > 1e7 or math.abs(ay) > 1e7 then
        return
    end

    -- The upper vanilla shelf is inserted 8 px below this slot. Searching
    -- 13 px catches it but does not mistake the lower row (30 px below) for it.
    if not DoesWorldExistAt(ax - 4, ay - 4, ax + 4, ay + 13) then
        -- Native #509 can own SimplePhysics during chunk loading. Do not
        -- claim or undo its hold. Recover only once the original slot exists.
        state.stable = 0
        return
    end

    local has_support = RaytracePlatforms(ax - 2, ay, ax - 2, ay + 13)
        or RaytracePlatforms(ax + 2, ay, ax + 2, ay + 13)
    recover(entity, ax, ay)
    if has_support then
        local _, y = EntityGetTransform(entity)
        if y <= ay + 13 then
            state.stable = state.stable + 1
        end
        release(entity, state, native_hold)
        if state.stable >= support_ticks then
            state.retired = true -- don't interfere with later digging/stealing
        end
        return
    end

    state.stable = 0
    if not native_hold then
        local physics = EntityGetFirstComponent(entity, "SimplePhysicsComponent")
        if physics ~= nil then
            EntitySetComponentIsEnabled(entity, physics, false)
            state.disabled = physics
        end
    end
end

function M.on_world_update()
    local frame = GameGetFrameNum()
    if frame % scan_period ~= 2 then
        return
    end
    local tick = math.floor(frame / scan_period)
    local cx, cy = GameGetCameraPos()
    -- Vanilla places a nearby shop_hitbox with tag 'shop'. Without it,
    -- use a slower fallback: the hitbox itself can be missing on a replica.
    local shops = EntityGetInRadiusWithTag(cx, cy, range, "shop") or {}
    if #shops > 0 or tick % 4 == 0 then
        for _, tag in ipairs({ "card_action", "wand" }) do
            for _, entity in ipairs(EntityGetInRadiusWithTag(cx, cy, range, tag) or {}) do
                -- Deduplicate multi-tagged entities without advancing stable
                -- support twice in one scan.
                if local_state[entity] == nil or local_state[entity].tick ~= tick then
                    update(entity, tick)
                end
            end
        end
    end
    -- Release our own component gates after nearby scanning stops. Keep a
    -- tiny per-entity retirement flag until the item is actually unloaded.
    if tick % 13 == 0 then
        for entity, state in pairs(local_state) do
            if not EntityGetIsAlive(entity) then
                local_state[entity] = nil
            elseif not state.retired and tick - state.tick > 13 then
                if state.disabled ~= nil then
                    local _, native_hold = anchor_info(entity)
                    release(entity, state, native_hold)
                end
                local_state[entity] = nil
            end
        end
    end
end

return M
