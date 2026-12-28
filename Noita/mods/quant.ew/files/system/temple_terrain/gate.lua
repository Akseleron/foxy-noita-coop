-- These are the only now-audited altar callbacks that create physics props.
-- Shop shelves are terrain, not entities. Never write/rebuild those here.
local M = {}
local bounds = {
    spawn_motordoor = { 56, 56, 76 },
    spawn_pressureplate = { 12, 8, 18 },
    spawn_worm_deflector = { 28, 30, 40 },
    guardian = { 28, 24, 88 },
}

function M.known(name)
    return bounds[name] ~= nil and name ~= "guardian"
end

function M.loaded(name, x, y)
    local b = bounds[name]
    return b ~= nil and DoesWorldExistAt(x-b[1], y-b[2], x+b[1], y+b[3])
end

function M.guardian_ready(entity, x, y)
    if EntityGetFilename(entity) ~= "data/entities/misc/spawn_necromancer_shop.xml" then
        return true
    end
    if M.loaded("guardian", x, y) then return true end
    local marker = EntityGetFirstComponentIncludingDisabled(entity, "VariableStorageComponent", "ew_foxy_guardian_wait")
    local frame = GameGetFrameNum()
    if marker then
        return frame - ComponentGetValue2(marker, "value_int") >= 540
    end
    EntityAddComponent2(entity, "VariableStorageComponent", { _tags = "ew_foxy_guardian_wait", value_int = frame })
    return false
end

return M
