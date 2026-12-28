-- Nested draws must restore the enclosing action's hook, even if a spell
-- fails. Forward the results directly instead of allocating a table per draw.
local function finish_action(previous, ok, ...)
    SetRandomSeed = previous
    if not ok then error((...), 0) end
    return ...
end

for i = #actions, 1, -1 do
    local action = actions[i]

    local func = action.action
    action.action = function(...)
        if reflecting then
            return func(...)
        end

        local oldSetRandomSeed = SetRandomSeed

        local updated = GetUpdatedEntityID()
        local shooter = EntityGetRootEntity(updated)
        local seed
        if EntityHasTag(shooter, "ew_client") then
            seed = tonumber(GlobalsGetValue("ew_action_rng_" .. EntityGetName(shooter), "0")) or 0
        else
            local cached = GlobalsGetValue("ew_player_action_rng", "0")
            if cached ~= "0" then
                seed = tonumber(cached)
            else
                local x, y = EntityGetTransform(updated)
                seed = math.floor(x * y + GameGetFrameNum())
                GlobalsSetValue("ew_player_action_rng", tostring(seed))
            end
        end

        SetRandomSeed = function()
            oldSetRandomSeed(seed, seed)
        end

        return finish_action(oldSetRandomSeed, pcall(func, ...))
    end
end

local orig = GetUpdatedEntityID

function GetUpdatedEntityID()
    local ent = EntityGetRootEntity(orig())
    return ent
end
