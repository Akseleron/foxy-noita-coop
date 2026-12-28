local M = {}

function M.is_statue(entity)
    return entity ~= nil and entity ~= 0 and EntityHasTag(entity, "heart_statue")
end

function M.position(entity)
    -- While carried, the heart is parented to another player's inventory.
    -- Its own transform can still be the last place it touched the ground.
    local root = EntityGetRootEntity(entity)
    if root ~= nil and root ~= 0 and root ~= entity and EntityGetIsAlive(root) then
        local x, y = EntityGetTransform(root)
        if x ~= nil and y ~= nil then
            return x, y
        end
    end
    return EntityGetTransform(entity)
end

return M
