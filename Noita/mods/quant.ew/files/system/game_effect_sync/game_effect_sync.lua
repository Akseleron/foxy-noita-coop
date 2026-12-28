-- This module syncs effects (like being on fire) from clients to everyone else.

local rpc = net.new_rpc_namespace()

local effect_sync = {}

local IGNORE_EFFECTS = {
    POLYMORPH = true,
    POLYMORPH_RANDOM = true,
    POLYMORPH_CESSATION = true,
    POLYMORPH_UNSTABLE = true,
    NO_WAND_EDITING = true,
    RESPAWN = true,
}

local REMOVE_EFFECTS = {
    POLYMORPH = true,
    POLYMORPH_RANDOM = true,
    POLYMORPH_CESSATION = true,
    POLYMORPH_UNSTABLE = true,
}

function effect_sync.get_ent_effects(entity, perks, permanent)
    local filename = EntityGetFilename(entity)
    local list = {}
    for _, ent in ipairs(EntityGetAllChildren(entity) or {}) do
        -- Do not include disabled components here
        if EntityHasTag(ent, "projectile") then --or EntityGetFirstComponentIncludingDisabled(ent, "LifetimeComponent") ~= nil then
            table.insert(list, ent)
        else
            local com = EntityGetFirstComponent(ent, "GameEffectComponent")
            if com ~= nil then
                local name = ComponentGetValue2(com, "effect")
                local owned = EntityHasTag(ent, "perk_entity")
                if owned and permanent and ComponentGetValue2(com, "frames") == -1 then
                    local source = EntityGetFilename(ent)
                    if source and source ~= "" then permanent[source] = true end
                end
                if
                    not IGNORE_EFFECTS[name]
                    and filename ~= EntityGetFilename(ent)
                    and (not owned or perks)
                then
                    table.insert(list, ent)
                elseif
                    REMOVE_EFFECTS[name]
                    and ctx.my_player.entity ~= entity
                    and (ctx.my_id ~= ctx.host_id or player_fns.get_player_data_by_local_entity_id(entity) ~= nil)
                then
                    EntityKill(ent)
                end
            end
        end
    end
    return list
end

-- First occurrence, matching the original positional wire table.
local effect_numbers = {}
for i, path in ipairs(constants.game_effects) do
    effect_numbers[path] = effect_numbers[path] or i
end

function effect_sync.get_sync_data(entity, perks)
    local effects = effect_sync.get_ent_effects(entity, perks)
    local sync_data = {}
    for _, effect in ipairs(effects) do
        local name = EntityGetFilename(effect)
        if name ~= nil and name ~= "" then
            table.insert(sync_data, effect_numbers[name] or name)
        end
    end
    return sync_data
end

local refresh,reset_refresh=dofile_once("mods/quant.ew/files/core/state_refresh.lua").empty(15)
effect_sync.on_peer_welcome=reset_refresh

function effect_sync.on_world_update()
    if GameGetFrameNum() % 15 == 9 then
        local sync_data = effect_sync.get_sync_data(ctx.my_player.entity, false)
        if refresh(GameGetFrameNum(),ctx.my_player.entity,#sync_data==0) then
            rpc.send_effects(sync_data, false)
        end
    end
end

function effect_sync.remove_all_effects(entity, perks)
    local effects = effect_sync.get_ent_effects(entity, perks)
    for _, effect in ipairs(effects) do
        EntityKill(effect)
    end
end

local function get_name(effect)
    local com = EntityGetFirstComponentIncludingDisabled(effect, "GameEffectComponent")
    local name
    if com == nil then
        name = EntityGetFilename(effect)
    else
        name = ComponentGetValue2(com, "effect")
        if name == "CUSTOM" then
            name = ComponentGetValue2(com, "custom_effect_id")
        end
    end
    return name
end

-- The sender emits only a table index or an XML resource path. Check
-- the entire snapshot before changing the replica. An invalid list must
-- not be interpreted as a request to remove every active effect.
local function resources(effects)
    if type(effects) ~= "table" then return end
    local files, count = {}, 0
    for i, effect in pairs(effects) do
        if type(i) ~= "number" or i < 1 or i % 1 ~= 0 or i > 1024 then return end
        local name = effect
        if type(effect) == "number" then name = constants.game_effects[effect] end
        if type(name) ~= "string" or #name > 1024 or name:find("[%c:\\]")
            or not (name:match("^data/") or name:match("^mods/[^/]+/"))
            or not name:match("%.[Xx][Mm][Ll]$") or name:find("/%.%./") or name:find("/%./")
            or name:find("//", 1, true) then return end
        files[i] = name
        count = count + 1
    end
    for i = 1, count do if not files[i] then return end end
    return files
end

function effect_sync.apply_effects(effects, entity, perks)
    if not entity or entity == 0 or not EntityGetIsAlive(entity) then return end
    local files = resources(effects)
    if not files then return end
    -- A temporary effect can arrive before its reliable perk snapshot.
    -- Once the perk owns the permanent child, the next effect refresh
    -- must neither recreate nor delete it. Retain the newest instance
    -- for a repeated transient effect, as in the original nested scan.
    local permanent = not perks and {} or nil
    local old = effect_sync.get_ent_effects(entity, perks, permanent)
    local by_file, retained = {}, {}
    for i = #old, 1, -1 do
        local id = old[i]
        if EntityGetIsAlive(id) then
            local kind = get_name(id)
            if retained[kind] then
                EntityKill(id)
            else
                retained[kind] = id
                by_file[EntityGetFilename(id)] = id
            end
        end
    end
    local active, seen = {}, {}
    for _, name in ipairs(files) do
        if not seen[name] and not (permanent and permanent[name]) then
            seen[name] = true
            local child = by_file[name]
            if not child then
                child = EntityLoad(name)
                if child and child ~= 0 then
                    EntityAddTag(child, "ew_received_effect")
                    EntityAddChild(entity, child)
                end
            end
            if child and child ~= 0 and EntityGetIsAlive(child) then
                local com = EntityGetFirstComponentIncludingDisabled(child, "GameEffectComponent")
                if com and com ~= 0 and ComponentGetValue2(com, "frames") ~= -1 then
                    ComponentSetValue2(com, "frames", 999999999)
                end
                active[get_name(child)] = true
            end
        end
    end
    for name, id in pairs(retained) do
        if not active[name] and EntityGetIsAlive(id) then EntityKill(id) end
    end
    local is_on_fire = active.ON_FIRE
    local damage_model = EntityGetFirstComponentIncludingDisabled(entity, "DamageModelComponent")
    if damage_model ~= nil then
        if not is_on_fire then
            ComponentSetValue2(damage_model, "mFireProbability", 0)
            ComponentSetValue2(damage_model, "mFireFramesLeft", 0)
            ComponentSetValue2(damage_model, "mFireDurationFrames", 0)
        else
            ComponentSetValue2(damage_model, "mFireProbability", 100)
            ComponentSetValue2(damage_model, "mFireFramesLeft", 1600)
            ComponentSetValue2(damage_model, "mFireDurationFrames", 1600)
        end
    end
end

rpc.opts_snapshot()
function rpc.send_effects(effects, perks)
    local player = ctx.rpc_player_data
    if not player or player == ctx.my_player or perks ~= false then return end
    effect_sync.apply_effects(effects, player.entity, false)
end

return effect_sync
