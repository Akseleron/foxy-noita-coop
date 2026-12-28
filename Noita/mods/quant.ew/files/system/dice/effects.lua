-- Loaded in the die's LuaComponent state, never in the network context.
local M = {}

function M.begin(entity, x, y)
    local rolling, seed, gid, owner, last = nil, nil, nil, true, nil
    for _, var in ipairs(EntityGetComponentIncludingDisabled(entity, "VariableStorageComponent") or {}) do
        local name = ComponentGetValue2(var, "name")
        if name == "rolling" then
            rolling = var
        elseif name == "ew_gid_lid" then
            gid = ComponentGetValue2(var, "value_string")
            owner = ComponentGetValue2(var, "value_bool")
        elseif name == "ew_rng" then
            seed = ComponentGetValue2(var, "value_int")
        elseif name == "ew_foxy_last_roll" then
            last = var
        end
    end
    if not rolling or ComponentGetValue2(rolling, "value_int") == 0 then return end
    -- If DES first sees an already rolling die, the high word of its
    -- initial current_stains is zero. Match that seed until the first idle.
    if gid and seed == nil then seed = 0 end
    -- A replica can finish before the next DES idle update. While the
    -- previous active state is in transit Rust sets its counter back to 4.
    -- Keep its resolved face without re-running the same roll.
    if seed and last and ComponentGetValue2(last, "value_int") == seed then
        local face = ComponentGetValue2(last, "value_string")
        for _, sprite in ipairs(EntityGetComponent(entity, "SpriteComponent") or {}) do
            if ComponentGetValue2(sprite, "rect_animation") ~= face then
                ComponentSetValue2(sprite, "rect_animation", face)
            end
        end
        if owner then ComponentSetValue2(rolling, "value_int", 0) end
        return
    end
    if seed then
        SetRandomSeed(seed, 0)
    else
        -- An unsynchronized die has no DES seed yet. Retain vanilla RNG.
        SetRandomSeed(GameGetFrameNum(), x + y + entity)
    end
    return { entity=entity, owner=owner, rolling=rolling, gid=gid, seed=seed, last=last }
end

function M.finish(roll)
    if not roll.seed or not EntityGetIsAlive(roll.entity)
        or ComponentGetValue2(roll.rolling, "value_int") ~= 0 then return end
    local sprite = EntityGetFirstComponentIncludingDisabled(roll.entity, "SpriteComponent")
    if not sprite then return end
    local face = ComponentGetValue2(sprite, "rect_animation")
    if not roll.last then
        EntityAddComponent2(roll.entity, "VariableStorageComponent", {
            name="ew_foxy_last_roll", value_int=roll.seed, value_string=face,
        })
    else
        ComponentSetValue2(roll.last, "value_int", roll.seed)
        ComponentSetValue2(roll.last, "value_string", face)
    end
end

-- DES already replicates ordinary projectiles and chests. The only
-- exception here is gold_nugget, which is deliberately personal.
function M.projectile(roll, projectile)
    if not roll.seed or not roll.gid or not projectile or projectile == 0
        or not EntityGetIsAlive(projectile) or not EntityHasTag(projectile, "gold_nugget") then return end
    roll.gold = (roll.gold or 0) + 1
    CrossCall("ew_foxy_die_gold", projectile, roll.gid, roll.seed, roll.gold)
end

return M
