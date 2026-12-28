-- Only the owner executes the vanilla money drop for a synchronized monster.
-- The exact spawned nugget recipe is then sent to interested peers. Native EW
-- excludes gold_nugget from entity replication, so do not strip that tag.
local vanilla_do_money_drop = do_money_drop
local function read_var(entity, name)
    for _, c in ipairs(EntityGetComponentIncludingDisabled(entity, "VariableStorageComponent") or {}) do
        if ComponentGetValue2(c, "name") == name then return c end
    end
end
local function source_gid(entity)
    local c = read_var(entity, "ew_gid_lid")
    if c then
        local gid = ComponentGetValue2(c, "value_string")
        if type(gid) == "string" and string.match(gid, "^%d+$") then
            return gid, ComponentGetValue2(c, "value_bool")
        end
    end
end

function do_money_drop(amount_multiplier, trick_kill)
    local monster = GetUpdatedEntityID()
    if GlobalsGetValue("ew_foxy_gold_authority_v2", "0") ~= "1" then
        return vanilla_do_money_drop(amount_multiplier, trick_kill)
    end
    local gid, owned = source_gid(monster)
    if not gid then
        -- A late DES death has no GID. The owner's recipe already accounts
        -- for its gold, including expired or collected copies. Leave other
        -- untracked entities on the normal pickup path.
        if EntityHasTag(monster, "ew_foxy_replayed_enemy_death") then return end
        return vanilla_do_money_drop(amount_multiplier, trick_kill)
    end
    if not owned then return end

    local seq = read_var(monster, "ew_foxy_gold_drop_seq")
    if not seq then
        seq = EntityAddComponent2(monster, "VariableStorageComponent", {
            name = "ew_foxy_gold_drop_seq", value_int = 0,
        })
    end
    local batch = ComponentGetValue2(seq, "value_int") + 1
    ComponentSetValue2(seq, "value_int", batch)

    local spawned = {}
    local original_loader = load_gold_entity
    load_gold_entity = function(file, x, y, no_timer)
        local e = original_loader(file, x, y, no_timer)
        if e and e ~= 0 then
            local id = "m:" .. gid .. ":" .. batch .. ":" .. (#spawned + 1)
            EntityAddComponent2(e, "VariableStorageComponent", {
                name = "ew_foxy_gold_id", value_string = id,
            })
            spawned[#spawned + 1] = { e, id, file, x, y, no_timer == true }
        end
        return e
    end
    local ok, err = pcall(vanilla_do_money_drop, amount_multiplier, trick_kill)
    load_gold_entity = original_loader
    -- Preserve the actual denomination, including the giant statue. The
    -- trigger on this physical copy belongs only to its local collector.
    for _, v in ipairs(spawned) do
        local e = v[1]
        if EntityGetIsAlive(e) then
            local g, h = read_var(e, "gold_value"), read_var(e, "hp_value")
            local lifetime = EntityGetFirstComponentIncludingDisabled(e, "LifetimeComponent")
            local no_timer = v[6] or not lifetime or lifetime == 0
                or ComponentGetValue2(lifetime, "lifetime") == -1
            CrossCall("ew_foxy_gold_spawn_v2", e, v[2], v[3], v[4], v[5], no_timer,
                g and ComponentGetValue2(g, "value_int") or 10,
                h and ComponentGetValue2(h, "value_float") or 0, 0)
        end
    end
    if not ok then error(err) end
end
