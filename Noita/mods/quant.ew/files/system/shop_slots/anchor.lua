-- Keep private paid stock at its original slot throughout generation/streaming.
-- No reliance on a camera scan or a temporary platform test: terrain can be
-- streamed in after the item and native shop sprites must remain pickable.
local M = {}
local pin_name = "foxy_ew_shop_pin_v2"
local pin_tag = "ew_foxy_shop_pin_v2"
local tick_path = "mods/quant.ew/files/system/shop_slots/anchor_tick.lua"
local function component(entity, kind, ...)
    -- An empty string filters out the native price and velocity components.
    local c = EntityGetFirstComponentIncludingDisabled(entity, kind, ...)
    if c and c ~= 0 then return c end
end
local function root(entity)
    return entity and entity ~= 0 and EntityGetIsAlive(entity) and EntityGetRootEntity(entity) == entity
end
local function pin_metadata(entity)
    return component(entity, "VariableStorageComponent", pin_tag)
end
local function cost(entity)
    return component(entity, "ItemCostComponent")
end

function M.release(entity)
    local p = pin_metadata(entity)
    if not p then return end
    local v = component(entity, "VelocityComponent")
    if v and ComponentGetValue2(p, "value_bool") then
        ComponentSetValue2(v, "gravity_y", ComponentGetValue2(p, "value_float"))
    end
    local lua = component(entity, "LuaComponent", pin_tag)
    if lua then EntityRemoveComponent(entity, lua) end
    EntityRemoveComponent(entity, p)
end

function M.tick(entity)
    local p = pin_metadata(entity)
    if not p then return end
    if not root(entity) then M.release(entity); return end
    local c = cost(entity)
    if not c then
        M.release(entity); return
    end
    local sx, sy = ComponentGetValue2(p, "value_string"):match("^([^:]+):([^:]+)$")
    sx, sy = tonumber(sx), tonumber(sy)
    if not sx or not sy or sx ~= sx or sy ~= sy then M.release(entity); return end
    local px, py, r = EntityGetTransform(entity)
    if px ~= sx or py ~= sy then EntitySetTransform(entity, sx, sy, r) end
    local vel = component(entity, "VelocityComponent")
    if vel then
        if not ComponentGetValue2(p, "value_bool") then
            ComponentSetValue2(p, "value_float", ComponentGetValue2(vel, "gravity_y") or 0)
            ComponentSetValue2(p, "value_bool", true)
        end
        ComponentSetValue2(vel, "gravity_y", 0)
        ComponentSetValue2(vel, "mVelocity", 0, 0)
    end
end

function M.attach(entity, x, y)
    if not root(entity) or type(x) ~= "number" or type(y) ~= "number" then return false end
    local c = cost(entity)
    if not c then return false end
    if not pin_metadata(entity) then
        EntityAddComponent2(entity, "VariableStorageComponent", {
            _tags=pin_tag .. ",ew_remove_on_send",
            name=pin_name, value_string=tostring(x) .. ":" .. tostring(y),
            value_bool=false,
        })
    end
    if not component(entity, "LuaComponent", pin_tag) then
        EntityAddComponent2(entity, "LuaComponent", {
            _tags=pin_tag .. ",ew_remove_on_send,enabled_in_world",
            script_source_file=tick_path, execute_every_n_frame=1,
            remove_after_executed=false,
        })
    end
    M.tick(entity)
    return true
end

return M
