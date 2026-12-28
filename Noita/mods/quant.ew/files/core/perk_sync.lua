-- Perks are complete positive count maps. An absent key means zero.
-- Keep *replica* children separate from the local inventory and world flags.
local M = {}
local function alive(id)
    return id and id ~= 0 and EntityGetIsAlive(id)
end

-- Far above the vanilla pool. Bound malformed counts before any spawn loop,
-- then spread valid late arrivals over game ticks.
local MAX_TOTAL, PER_TICK = 4096, 16

-- A status packet may have materialized the very same effect a few
-- frames before the reliable perk record. With load=true the native
-- function can return this existing child *and* load a second one.
-- Adopt only children created by the status receiver. Do not steal a
-- local potion, a second stack or a projectile with an attached effect.
function M.effect(entity, name)
    if name ~= "CUSTOM" and EntityHasTag(entity, "ew_client") then
        for _, child in ipairs(EntityGetAllChildren(entity) or {}) do
            if EntityHasTag(child, "ew_received_effect") and not EntityHasTag(child, "perk_entity")
                and not EntityHasTag(child, "projectile") then
                local c = EntityGetFirstComponent(child, "GameEffectComponent")
                if c and c ~= 0 and ComponentGetValue2(c, "effect") == name then
                    EntityRemoveTag(child, "ew_received_effect")
                    return c, child
                end
            end
        end
    end
    return GetGameEffectLoadTo(entity, name, true)
end

function M.receive(player, snapshot)
    if type(snapshot) ~= "table" or not player or not ctx.my_player or player == ctx.my_player
        or player.peer_id == ctx.my_id or player.entity == ctx.my_player.entity then return false end
    local total = 0
    for id, count in pairs(snapshot) do
        if type(id) ~= "string" or #id == 0 or #id > 256 or type(count) ~= "number"
            or count < 1 or count % 1 ~= 0 then return false end
        total = total + count
        if total > MAX_TOTAL then return false end
    end
    local s = player.perk_replica or {}
    s.wanted, s.pending = snapshot, true
    player.perk_replica = s
    return true
end

local function can_replace(player, entity)
    if player.currently_polymorphed or EntityHasTag(entity, "ew_notplayer")
        or EntityHasTag(entity, "heart_statue") then return false end
    for _, other in pairs(ctx.players) do
        if other ~= player and alive(other.entity) and EntityGetRootEntity(other.entity) == entity then
            return false -- A real carried heart could be destroyed with its parent.
        end
    end
    return true
end

-- Scripted perks may have changed components on the player itself. Do not
-- run their vanilla removal callbacks here: those alter the local player's
-- global flags. Recreate only a normal, empty-handed remote replica using
-- the usual skin, native registration and latest network inventory.
local function replace(player, s)
    local old = player.entity
    local x, y = EntityGetTransform(old)
    player.twwe = nil
    player_fns.replace_player_entity(nil, player)
    local new = player.entity
    if new == old or not alive(new) then return end
    if alive(old) then EntityKill(old) end
    EntitySetTransform(new, x, y)
    EntityApplyTransform(new, x, y)
    s.pending = true
end

local function remove_layer(entity, s, id)
    for child in pairs(s.layers[id]) do
        if alive(child) and EntityGetRootEntity(child) == entity and EntityHasTag(child, "perk_entity") then
            local shared = false
            for other, children in pairs(s.layers) do
                if other ~= id and children[child] and s.wanted[other] then shared = true; break end
            end
            if not shared then EntityKill(child) end
        end
    end
    s.layers[id] = nil
end

function M.apply(player, api)
    local s, entity = player.perk_replica, player.entity
    if not s or not ctx.my_player or player.dc or (not s.pending and s.body == entity)
        or player == ctx.my_player or player.peer_id == ctx.my_id or entity == ctx.my_player.entity
        or not alive(entity) or not EntityHasTag(entity, "ew_client") then return end
    local storage = EntityGetFirstComponent(entity, "VariableStorageComponent", "ew_current_perks")
    if not storage or storage == 0 then return end
    if s.body ~= entity then
        s.body, s.layers = entity, {}
        s.counts = util.get_ent_variable(entity, "ew_current_perks") or {}
    end
    s.pending = true
    local counts, wanted = s.counts, s.wanted
    local changed, left = false, PER_TICK
    for id, count in pairs(counts) do
        if (wanted[id] or 0) < count then
            if wanted[id] or not s.layers[id] or api.scripted(id) then
                if can_replace(player, entity) then
                    replace(player, s)
                end
                return
            end
            remove_layer(entity, s, id)
            counts[id], changed = nil, true
        end
    end
    s.pending = false
    for id, count in pairs(wanted) do
        local current = counts[id] or 0
        if current < count then
            local info = api.resolve(id)
            if info then
                local children = s.layers[id] or {}
                s.layers[id] = children
                while current < count and left > 0 do
                    current, left = current + 1, left - 1
                    api.grant(player, info, current, children)
                    counts[id], changed = current, true
                end
                if current < count then s.pending = true; break end
            end
        end
    end
    player.twwe = counts.EDIT_WANDS_EVERYWHERE and true or nil
    if changed then util.set_ent_variable(entity, "ew_current_perks", counts) end
end

return M
