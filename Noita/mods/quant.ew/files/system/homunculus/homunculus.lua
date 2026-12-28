local rpc = net.new_rpc_namespace()
local homunculus = {}

-- EntityGetWithTag("lukki") is an engine-wide scan. It used to run once per
-- frame per player, including for players who never took the perk. Lukki perk
-- entities are created/destroyed rarely, so the owning scan is cached per
-- player entity and refreshed periodically; positions are still read every
-- frame off the cached list.
local LUKKI_RESCAN_INTERVAL = 20
local lukki_cache = {}

local function get_lukki(entity)
    local frame = GameGetFrameNum()
    local cached = lukki_cache[entity]
    if cached == nil or frame - cached.frame >= LUKKI_RESCAN_INTERVAL then
        -- Drop entries for players that no longer exist so this can't grow.
        for ent, _ in pairs(lukki_cache) do
            if not EntityGetIsAlive(ent) then
                lukki_cache[ent] = nil
            end
        end
        local found = {}
        for _, child in ipairs(EntityGetWithTag("lukki") or {}) do
            if EntityHasTag(child, "perk_entity") then
                -- EntityGetComponent returns nil (not an empty table) when the
                -- entity has no such component.
                local comps = EntityGetComponent(child, "VariableStorageComponent")
                local var = comps ~= nil and comps[2] or nil
                if var ~= nil and ComponentGetValue2(var, "value_int") == entity then
                    table.insert(found, child)
                end
            end
        end
        cached = { frame = frame, list = found }
        lukki_cache[entity] = cached
    end
    local alive = {}
    for _, child in ipairs(cached.list) do
        if EntityGetIsAlive(child) then
            table.insert(alive, child)
        end
    end
    return alive
end

-- Register a locally-spawned minion in the cache straight away. Without this
-- the receiver below re-derives `#l` from a list that is up to
-- LUKKI_RESCAN_INTERVAL frames stale, so every message that arrives before the
-- next rescan spawns `#lu - #l` minions again.
local function add_lukki(entity, child)
    local cached = lukki_cache[entity]
    if cached ~= nil then
        table.insert(cached.list, child)
    end
end

local function get_entities(entity)
    local homunculy = {}
    local ghost = {}
    for _, child in ipairs(EntityGetAllChildren(entity) or {}) do
        if EntityHasTag(child, "homunculus") and EntityGetIsAlive(child) then
            table.insert(homunculy, child)
        elseif (
            EntityHasTag(child, "angry_ghost")
            or EntityHasTag(child, "hungry_ghost")
            or EntityHasTag(child, "ghostly_ghost")
            or EntityHasTag(child, "death_ghost")
        ) and EntityGetIsAlive(child) then
            table.insert(ghost, child)
        end
    end
    return homunculy, get_lukki(entity), ghost
end
rpc.opts_reliable()
function rpc.send_positions(ho, lu, gh, f)
    local player = ctx.rpc_player_data
    local entity = player and player.entity
    if not entity or entity == 0 or not EntityGetIsAlive(entity)
        or not ctx.my_player or ctx.rpc_peer_id == ctx.my_id or ctx.my_player.entity == entity
        or type(ho) ~= "table" or type(lu) ~= "table" or type(gh) ~= "table" or type(f) ~= "number" then
        return
    end
    -- This may be the last packet. Find even a Lukki created since the
    -- previous scan, because no periodic non-empty snapshot will follow.
    if #ho == 0 and #lu == 0 and #gh == 0 then lukki_cache[entity] = nil end
    local h, l, g = get_entities(entity)
    if #lu > #l and lukki_cache[entity].frame ~= GameGetFrameNum() then
        -- A newly restored replica may already own the missing child.
        lukki_cache[entity] = nil
        l = get_lukki(entity)
    end
    if #ho ~= 0 or #h ~= 0 then
        for i, child in ipairs(h) do
            if ho[i] == nil then
                EntityKill(child)
            else
                EntitySetTransform(child, ho[i][1], ho[i][2])
            end
        end
        for i = 1, #ho - #h do
            local n = EntityLoad("data/entities/misc/homunculus.xml", ho[#h + i][1], ho[#h + i][2])
            util.make_ephemerial(n)
            EntityAddChild(entity, n)
        end
    end
    if #lu ~= 0 or #l ~= 0 then
        for i, child in ipairs(l) do
            if lu[i] == nil then
                EntityKill(child)
            else
                util.set_phys_info(child, lu[i][3], player.fps)
            end
        end
        for i = #l + 1, #lu do
            local n = EntityLoad("data/entities/misc/perks/lukki_minion.xml", lu[i][1], lu[i][2])
            util.set_phys_info(n, lu[i][3], player.fps)
            EntityAddComponent(n, "VariableStorageComponent", {
                name = "owner_id",
                value_int = entity,
            })
            EntityRemoveComponent(n, EntityGetFirstComponent(n, "LuaComponent"))
            EntityAddTag(n, "perk_entity")
            util.make_ephemerial(n)
            add_lukki(entity, n)
        end
    end
    if #gh ~= 0 or #g ~= 0 then
        for i, child in ipairs(g) do
            if gh[i] == nil then
                EntityKill(child)
            else
                EntitySetTransform(child, gh[i][1], gh[i][2])
                local var
                for _, v in ipairs(EntityGetComponentIncludingDisabled(child, "VariableStorageComponent") or {}) do
                    if ComponentGetValue2(v, "name") == "ew_frame" then
                        var = v
                        break
                    end
                end
                if var == nil then
                    var = EntityAddComponent(child, "VariableStorageComponent")
                    ComponentSetValue2(var, "name", "ew_frame")
                end
                ComponentSetValue2(var, "value_int", f)
                local rnd = EntityGetFirstComponentIncludingDisabled(child, "VariableStorageComponent", "ew_ghost_rnd")
                if rnd ~= nil and type(gh[i][3]) == "number" then
                    ComponentSetValue2(rnd, "value_float", gh[i][3])
                end
            end
        end
    end
end

local function publish(h, l, g)
    local ho, lu, gh = {}, {}, {}
    for _, child in ipairs(h) do
        local x, y = EntityGetTransform(child)
        table.insert(ho, { x, y })
    end
    for _, child in ipairs(l) do
        local x, y = EntityGetTransform(child)
        table.insert(lu, { x, y, util.get_phys_info(child) })
    end
    for _, child in ipairs(g) do
        local x, y = EntityGetTransform(child)
        local rnd = EntityGetFirstComponentIncludingDisabled(child, "VariableStorageComponent", "ew_ghost_rnd")
        -- tiny_ghost_move initializes the seed on its first tick. Until
        -- then the ghost still owns a slot and must not retire its replica.
        if rnd ~= nil then rnd = ComponentGetValue2(rnd, "value_float") end
        table.insert(gh, { x, y, rnd })
    end
    rpc.send_positions(ho, lu, gh, GameGetFrameNum())
end

local function changed(previous, current)
    if #previous ~= #current then return true end
    for i = 1, #current do
        if previous[i] ~= current[i] then return true end
    end
    return false
end

local last_h, last_l, last_g
local was_recovering = false
function homunculus.on_world_update()
    local recovering = not ctx.is_host and ctx.proxy_opt.foxy_recovering
    local resumed = was_recovering and not recovering
    local entity = ctx.my_player and ctx.my_player.entity
    if not entity or entity == 0 or not EntityGetIsAlive(entity) then
        if recovering then was_recovering = true end
        return
    end
    if resumed then lukki_cache[entity] = nil end
    local h, l, g = get_entities(entity)
    -- Keep roster transitions in the same reliable stream. Repeated poses
    -- during recovery are obsolete before they can be delivered. A local
    -- restart during recovery has no previous roster to compare against.
    local pose = not recovering and (#h > 0 or #l > 0 or #g > 0)
    if resumed or pose or (last_h and (changed(last_h, h) or changed(last_l, l) or changed(last_g, g))) then
        publish(h, l, g)
    end
    last_h, last_l, last_g = h, l, g
    was_recovering = recovering
end
return homunculus
