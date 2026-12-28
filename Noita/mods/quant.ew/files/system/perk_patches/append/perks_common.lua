local function get_perk_with_id(perk_list, perk_id)
    for key, value in pairs(perk_list) do
        if (value.id == perk_id) then
            return value;
        end
    end
    return {}
end

local function hide_perk(perk_id)
    --print("Hiding perk", perk_id)
    local perk_data = get_perk_with_id(perk_list, perk_id)
    perk_data.not_in_default_perk_pool = true
end

local ff = false
if CrossCall ~= nil then
    ff = CrossCall("ew_ff")
end
if ff then
    hide_perk("REVENGE_RATS")
end

-- Most callbacks are safe to run on the other actor's body. A few
-- combine body effects with world flags, item spawns, or UI counters.
-- Only isolate these synchronous callbacks. Keep the engine's original
-- implementation and restore the Lua environment even on mod errors.
local function scoped(id, fn)
    local data = get_perk_with_id(perk_list, id)
    local original = data.func
    if not original then return end
    data.func = function(item, player, name, count)
        if not EntityHasTag(player, "ew_client") then
            return original(item, player, name, count)
        end
        return fn(original, item, player, name, count)
    end
end

local function finish(ok, result)
    if not ok then error(result, 0) end
    return result
end

scoped("SHIELD", function(original, item, player, name, count)
    local read, write = GlobalsGetValue, GlobalsSetValue
    local level = tostring(count - 1)
    GlobalsGetValue = function(key, default)
        if key == "PERK_SHIELD_COUNT" then return level end
        return read(key, default)
    end
    GlobalsSetValue = function(key, value)
        if key == "PERK_SHIELD_COUNT" then level = value; return end
        return write(key, value)
    end
    local ok, result = pcall(original, item, player, name, count)
    GlobalsGetValue, GlobalsSetValue = read, write
    return finish(ok, result)
end)

local function mutation(original, item, player, name, count)
    local has, add = GameHasFlagRun, GameAddFlagRun
    local event, load = perk_pickup_event, EntityLoad
    local function personal(key)
        return key == "ATTACK_FOOT_CLIMBER" or key:sub(1,14) == "player_status_"
    end
    GameHasFlagRun = function(key)
        if key == "ATTACK_FOOT_CLIMBER" then return count > 1 end
        if personal(key) then return true end -- mutation handled by send_mutations
        return has(key)
    end
    GameAddFlagRun = function(key)
        if not personal(key) then return add(key) end
    end
    perk_pickup_event = function() end
    EntityLoad = function(file, ...)
        if file ~= "data/entities/items/pickup/potion_slime.xml"
            and file ~= "data/entities/particles/poof_white_appear.xml" then
            return load(file, ...)
        end
    end
    -- MOLD reads the pickup's position. No pickup item exists on a
    -- replica, so use the valid actor instead of querying entity 0.
    local ok, result = pcall(original, player, player, name, count)
    GameHasFlagRun, GameAddFlagRun = has, add
    perk_pickup_event, EntityLoad = event, load
    return finish(ok, result)
end

for _, id in ipairs({"MOLD", "CORDYCEPS", "FUNGAL_DISEASE", "ATTACK_FOOT",
                      "LEGGY_FEET", "ANGRY_GHOST", "HUNGRY_GHOST", "DEATH_GHOST"}) do
    scoped(id, mutation)
end

-- The second laser level normally scans every laser in the world, even
-- the local player's. Limit both local and remote upgrades to the owner.
local laser = get_perk_with_id(perk_list, "PERSONAL_LASER")
local upgrade = laser.func
if upgrade then
    laser.func = function(item, player, name, count)
        if count <= 1 then return upgrade(item, player, name, count) end
        local all = EntityGetWithTag
        EntityGetWithTag = function(tag)
            if tag ~= "personal_laser" then return all(tag) end
            local owned = {}
            for _, entity in ipairs(all(tag) or {}) do
                if EntityGetRootEntity(entity) == player then owned[#owned+1] = entity end
            end
            return owned
        end
        local ok, result = pcall(upgrade, item, player, name, count)
        EntityGetWithTag = all
        return finish(ok, result)
    end
end

local function string_split(s, splitter)
    local words = {}
    if s == nil or splitter == nil or s == "" then
        return {}
    end
    for word in string.gmatch(s, "([^" .. splitter .. "]+)") do
        table.insert(words, word)
    end
    return words
end

--this crosscall check may break it but idc enough to test
local s = ""
if CrossCall ~= nil then
    s = CrossCall("ew_perk_ban_list")
end
for _, perk in ipairs(string_split(s, ",")) do
    --print(perk)
    hide_perk(perk)
end
