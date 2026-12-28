local legs = {}

function legs.is_statue(entity)
    return entity ~= nil and entity ~= 0 and EntityGetIsAlive(entity) and EntityHasTag(entity, "heart_statue")
end

local function is_world_statue(entity)
    return legs.is_statue(entity) and EntityGetRootEntity(entity) == entity
end

local function get_animator(entity)
    return EntityGetFirstComponentIncludingDisabled(entity, "IKLimbsAnimatorComponent")
end

function legs.clear(entity)
    if not legs.is_statue(entity) then
        return
    end
    for _, child in ipairs(EntityGetAllChildren(entity) or {}) do
        if EntityGetName(child) == "hs_leg" then
            EntityRemoveFromParent(child)
            EntityKill(child)
        end
    end
    local animator = get_animator(entity)
    if animator then
        EntityRemoveComponent(entity, animator)
    end
end

function legs.clear_if_held(entity)
    if legs.is_statue(entity) and EntityGetRootEntity(entity) ~= entity then
        legs.clear(entity)
    end
end

function legs.start(entity)
    if not is_world_statue(entity) then
        legs.clear_if_held(entity)
        return false
    end
    legs.clear(entity)
    local animator = EntityAddComponent2(entity, "IKLimbsAnimatorComponent", {
        _tags = "enabled_in_world",
        ray_skip_material = CellFactory_GetType("rock_box2d_nohit_hard"),
        ground_attachment_ray_length_coeff = 0.75,
        future_state_samples = 5,
        leg_velocity_coeff = 30,
        no_ground_attachment_penalty_coeff = 0.01,
    })
    async(function()
        wait(1)
        -- Ignore delayed work from a previous run or from a statue now in an inventory.
        if not is_world_statue(entity) or get_animator(entity) ~= animator then
            return
        end
        local x, y = EntityGetTransform(entity)
        for _ = 1, 5 do
            local leg = EntityLoad("mods/quant.ew/files/system/heart_statue/heart_statue_leg.xml", x, y)
            local limb = EntityGetFirstComponentIncludingDisabled(leg, "IKLimbComponent")
            if limb then
                ComponentSetValue2(limb, "end_position", x, y)
                ComponentSetValue2(limb, "mJointWorldPos", x, y)
                ComponentSetValue2(limb, "mEndPrevPos", x, y)
            end
            EntityAddChild(entity, leg)
        end
    end)
    return true
end

return legs
