-- Reviewed against the vanilla Noita callbacks, not by a broad name pattern.
-- These entries create paid stock through generate_shop_{item,wand}.
local M = {}
local personal = dofile_once("mods/quant.ew/files/system/shop_slots/personal.lua")
local ordinary = {
    coalmine = true,
    coalmine_alt = true,
    crypt = true,
    excavationsite = true,
    hills = true,
    meat = true,
    boss_arena = true,
    robobase = true,
    shop_room = true,
    snowcastle_cavern = true,
    snowcave = true,
    temple_altar_left = true,
    temple_altar_right = true,
    temple_altar_right_snowcastle = true,
    temple_altar_right_snowcave = true,
    temple_altar_secret = true,
    the_end = true,
    tower = true,
    vault = true,
    winter = true,
    wizardcave = true,
}

local sale = {
    shop_room = true,
    boss_arena = true,
    temple_altar_left = true,
    temple_altar_right = true,
    temple_altar_right_snowcastle = true,
    temple_altar_right_snowcave = true,
    temple_altar_secret = true,
}

local special = { hills = true, the_end = true, winter = true }

local function biome(file)
    return type(file) == "string" and file:match("^data/scripts/biomes/([a-z_]+)%.lua$") or nil
end

function M.needs_extra_detour(file, fn)
    -- Upstream does not detour the cheap variant. When personal mode is
    -- disabled, the caller must still dispatch this locally, never via uniq.
    return fn == "spawn_cheap_shopitem" and sale[biome(file)] == true
end

function M.matches(file, fn)
    local name = biome(file)
    return (fn == "spawn_shopitem" and ordinary[name] == true)
        or (fn == "spawn_cheap_shopitem" and sale[name] == true)
        or (fn == "spawn_specialshop" and special[name] == true)
        or (fn == "spawn_all_shopitems" and name == "boss_arena")
end

function M.callback_key(file, fn, x, y)
    if not M.matches(file, fn) then return nil end
    -- Keep v4.6 local callback keys for save compatibility.
    return "ew_foxy_world_shop_callback_" .. fn .. "_" .. personal.slot(x, y)
end

function M.spawn(file, fn, x, y, ...)
    local original = _G[fn]
    if not M.matches(file, fn) or type(original) ~= "function" then
        return nil
    end
    if not personal.enabled() then
        return original(x, y, ...)
    end

    local old_item, old_wand = generate_shop_item, generate_shop_wand
    local has_temple_shelves = fn == "spawn_all_shopitems"
    local function wrap(generator)
        if type(generator) ~= "function" then
            return generator
        end
        return function(sx, sy, ...)
            local slot = personal.slot(sx, sy)
            if personal.was_stocked(slot) then
                return nil
            end
            local entity = generator(sx, sy, ...)
            if entity ~= nil and entity ~= 0 then
                local cost = EntityGetFirstComponentIncludingDisabled(entity, "ItemCostComponent")
                if cost ~= nil and cost ~= 0 then
                    personal.mark_private(entity, slot, sx, sy)
                    if has_temple_shelves then
                        EntityAddComponent2(entity, "VariableStorageComponent", {
                            _tags = "ew_synced_var",
                            name = "foxy_ew_shop_slot",
                            value_string = tostring(sx) .. ":" .. tostring(sy),
                        })
                    end
                end
            end
            return entity
        end
    end

    generate_shop_item, generate_shop_wand = wrap(old_item), wrap(old_wand)
    local ok, result = pcall(original, x, y, ...)
    generate_shop_item, generate_shop_wand = old_item, old_wand
    if not ok then
        error(result)
    end
    return result
end

return M
