-- Shared by the owner's appended vanilla helper and observed player bodies.
-- The sign selects the decoration. Resistance is a single boolean effect.
local halo = {}
local paths = {
    [1] = "data/entities/misc/perks/player_halo_light.xml",
    [-1] = "data/entities/misc/perks/player_halo_dark.xml",
}

local function side(level)
    if level >= 3 then return 1 end
    if level <= -3 then return -1 end
    return 0
end

function halo.update(entity, previous, current)
    local old, new = side(previous), side(current)
    if old == new then return false end

    if old ~= 0 then
        for _, child in ipairs(EntityGetAllChildren(entity) or {}) do
            local file = EntityGetIsAlive(child) and EntityGetFilename(child)
            if file == paths[1] or file == paths[-1] then
                EntityRemoveFromParent(child)
                EntityKill(child)
            end
        end
    end

    -- Do not undo a passive bonus twice, or undo and reapply on a signed
    -- jump. Scale the live value so other perks' multipliers are preserved.
    if old == 0 or new == 0 then
        local factor = new == 0 and 1 / 0.9 or 0.9
        for _, dm in ipairs(EntityGetComponent(entity, "DamageModelComponent") or {}) do
            for _, kind in ipairs({"fire", "holy"}) do
                local value = ComponentObjectGetValue2(dm, "damage_multipliers", kind)
                ComponentObjectSetValue2(dm, "damage_multipliers", kind, value * factor)
            end
        end
    end
    if new == 0 then return false end
    local x, y = EntityGetTransform(entity)
    local child = EntityLoad(paths[new], x, y)
    if not child or child == 0 then return false end
    EntityAddChild(entity, child)
    return true
end
return halo
