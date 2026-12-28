-- The vanilla altar clears every entity with perk_entity, even children
-- of other players. Keep the altar and mod callbacks intact, but exclude
-- remote children from that world-wide cleanup for the duration of the call.
local original_remove = IMPL_remove_all_perks
if original_remove then
    function IMPL_remove_all_perks(player, ...)
        local hidden = {}
        for _, child in ipairs(EntityGetWithTag("perk_entity") or {}) do
            local parent = EntityGetRootEntity(child)
            if parent and parent ~= 0 and parent ~= player and parent ~= child
                and (EntityHasTag(parent, "ew_client") or EntityHasTag(parent, "ew_peer")) then
                hidden[#hidden + 1] = child
                EntityRemoveTag(child, "perk_entity")
            end
        end
        local ok, result = pcall(original_remove, player, ...)
        for _, child in ipairs(hidden) do
            if EntityGetIsAlive(child) then EntityAddTag(child, "perk_entity") end
        end
        if not ok then error(result, 0) end
        GlobalsSetValue("ew_foxy_refresh_perks", "1")
        GlobalsSetValue("ew_foxy_altar_reset", "1")
        return result
    end
end

-- The pickup runs in a separate Lua state. Request a fresh owner sample
-- on the next 15-frame check, keeping the slower scan for external mods.
local original_pickup = perk_pickup
if original_pickup then
    function perk_pickup(item, player, ...)
        if player and player ~= 0 and EntityHasTag(player, "player_unit") then
            GlobalsSetValue("ew_foxy_refresh_perks", "1")
        end
        return original_pickup(item, player, ...)
    end
end
