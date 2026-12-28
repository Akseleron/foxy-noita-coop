-- Each player owns a perk list. A visible icon on a replica does not
-- authorize running the pickup script here. Unknown mod perks retain
-- their upstream body behaviour and the explicit global_perks API.
local M = {}
local category = {}
local function group(name, words)
    for id in words:gmatch("%S+") do
        assert(not category[id], id)
        category[id] = name
    end
end

-- Agreed benefits, individually switchable in the host's game rules.
group("team", [[
    NO_MORE_SHUFFLE EXTRA_MONEY GOLD_IS_FOREVER EXTRA_MONEY_TRICK_KILL
    TRICK_BLOOD_MONEY EXTRA_SHOP_ITEM PEACE_WITH_GODS UNLIMITED_SPELLS
]])

-- These used to be granted to the entire team silently. Affects AI
-- relationships, environmental hazards and/or the personal halo.
group("optional", [[
    GENOME_MORE_LOVE GENOME_MORE_HATRED GLOBAL_GORE
]])

-- Remote icon only. Includes side effects on the run, achievements,
-- item grants, private UI and changes to existing equipment. In
-- particular EXPLODING_GOLD sets the flag consulted by every nugget.
group("owner", [[
    EXPLODING_GOLD NO_WAND_EDITING GAMBLE PERKS_LOTTERY REMOVE_FOG_OF_WAR
    MEGA_BEAM_STONE ALWAYS_CAST EXTRA_SLOTS EXTRA_PERK FASTER_WANDS EXTRA_MANA
    HEARTS_MORE_EXTRA_HP MAP ADVENTURER HOMUNCULUS LUKKI_MINION
    EDIT_WANDS_EVERYWHERE ATTRACT_ITEMS RADAR_ENEMY WAND_RADAR ITEM_RADAR
    MOON_RADAR FOOD_CLOCK PLAGUE_RATS VOMIT_RATS REVENGE_RATS
]])

-- Replicate the effect on that body only. Do not give the local player
-- a copy. Scoped callbacks in perks_common protect per-run mutations,
-- remove duplicate item drops and keep shield counts per owner.
group("body", [[
    CRITICAL_HIT BREATH_UNDERWATER HOVER_BOOST FASTER_LEVITATION MOVEMENT_FASTER
    STRONG_KICK TELEKINESIS REPELLING_CAPE EXPLODING_CORPSES SAVING_GRACE
    INVISIBILITY LEVITATION_TRAIL VAMPIRISM EXTRA_HP GLASS_CANNON
    LOW_HP_DAMAGE_BOOST RESPAWN WORM_ATTRACTOR IRON_STOMACH
    PROTECTION_FIRE PROTECTION_RADIOACTIVITY PROTECTION_EXPLOSION PROTECTION_MELEE
    PROTECTION_ELECTRICITY TELEPORTITIS TELEPORTITIS_DODGE STAINLESS_ARMOUR
    WAND_EXPERIMENTER ABILITY_ACTIONS_MATERIALIZED PROJECTILE_HOMING
    PROJECTILE_HOMING_SHOOTER FREEZE_FIELD FIRE_GAS DISSOLVE_POWDERS
    BLEED_SLIME BLEED_OIL BLEED_GAS SHIELD REVENGE_EXPLOSION REVENGE_TENTACLE
    REVENGE_BULLET ATTACK_FOOT LEGGY_FEET CORDYCEPS MOLD WORM_SMALLER_HOLES
    PROJECTILE_REPULSION RISKY_CRITICAL FUNGAL_DISEASE PROJECTILE_SLOW_FIELD
    PROJECTILE_REPULSION_SECTOR PROJECTILE_EATER_SECTOR ORBIT ANGRY_GHOST
    HUNGRY_GHOST DEATH_GHOST ELECTRICITY EXTRA_KNOCKBACK LOWER_SPREAD LOW_RECOIL
    BOUNCE FAST_PROJECTILES NO_MORE_KNOCKBACK DUPLICATE_PROJECTILE
    CONTACT_DAMAGE MANA_FROM_KILLS ANGRY_LEVITATION LASER_AIM PERSONAL_LASER
]])

function M.category(id)
    return category[id]
end

-- A missing setting uses conservative defaults. '-' means the host
-- deliberately enabled every shareable entry. A third-party mod cannot
-- accidentally turn a vanilla body or private perk into a team reward.
function M.configure(disabled, extensions)
    local excluded, shared = {}, {}
    for id, kind in pairs(category) do
        if kind ~= "body" then excluded[id] = true end
        if kind == "team" or (kind == "optional" and disabled and disabled ~= "") then shared[id] = true end
    end
    for _,id in ipairs(extensions or {}) do
        if type(id)=="string" and #id>0 and #id<=256 and not category[id] then
            excluded[id], shared[id] = true, true
        end
    end
    for id in (disabled or ""):gmatch("[^,%s]+") do shared[id] = nil end
    return excluded, shared
end

-- Record increases, not each new incarnation of the replica. Recreating
-- a body or refreshing the same list cannot undo a local altar reset.
function M.observe(state, wanted, shared)
    local previous, pending = state.previous or {}, state.pending or {}
    for id in pairs(pending) do
        if (wanted[id] or 0) < pending[id] then pending[id] = nil end
    end
    for id, n in pairs(wanted) do
        if shared[id] and n > (previous[id] or 0) then pending[id] = n end
    end
    state.previous, state.pending = wanted, next(pending) and pending or nil
end

-- No more than the maximum earned level, even when two peers announce
-- the same perk while disconnected. Count again after each real pickup.
function M.deliver(state, budget, current, grant)
    if not state.pending then return budget end
    for id, target in pairs(state.pending) do
        local n = current(id)
        while n < target and budget > 0 do
            budget = budget - 1
            if not grant(id) then break end
            local after = current(id)
            if after <= n then break end
            n = after
        end
        if n >= target then state.pending[id] = nil end
    end
    if not next(state.pending) then state.pending = nil end
    return budget
end
return M
