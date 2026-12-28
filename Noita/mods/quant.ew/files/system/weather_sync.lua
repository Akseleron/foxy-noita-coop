local wire = dofile_once("mods/quant.ew/files/core/wire_fields.lua")
local rpc = net.new_rpc_namespace()

local module = {}

-- Not actually sure what most of these do, but they clearly are weather-related, so we'll sync them anyway.
local fields = {
    "time",
    "time_total",
    "day_count",
    "rain",
    "rain_target",
    "fog",
    "fog_target",
    "wind",
    "wind_speed",
    -- "wind_speed_sin_t", "wind_speed_sin", "clouds_01_target", "clouds_02_target", "gradient_sky_alpha_target",
    -- "sky_sunset_alpha_target",
}

function module.on_world_update_host()
    if GameGetFrameNum() % 120 ~= 0 then
        return
    end
    local ws = GameGetWorldStateEntity()
    local wsc = EntityGetFirstComponentIncludingDisabled(ws, "WorldStateComponent")
    if not wsc or wsc == 0 then return end
    local weather_pattern = {}
    for _, field in ipairs(fields) do
        table.insert(weather_pattern, ComponentGetValue2(wsc, field))
    end
    rpc.apply_weather(weather_pattern)
end

function rpc.apply_weather(weather_pattern)
    if ctx.rpc_peer_id ~= ctx.host_id or type(weather_pattern) ~= "table" then return end
    for i = 1, #fields do
        if not wire.number(weather_pattern[i]) then return end
    end
    local days = weather_pattern[3]
    if days % 1 ~= 0 or days < -2147483648 or days >= 2147483648 then return end
    local ws = GameGetWorldStateEntity()
    local wsc = EntityGetFirstComponentIncludingDisabled(ws, "WorldStateComponent")

    if not wsc or wsc == 0 then return end
    for i, field in ipairs(fields) do
        ComponentSetValue2(wsc, field, weather_pattern[i])
    end
end

return module
