-- Local visual load only. Never change projectile, material, collision, audio,
-- lifetime, damage, scripts, sprite or RNG state. No per-frame entity scan.
local M = {}
local digger = "data/entities/projectiles/deck/digger.xml"
local spit = "data/entities/projectiles/deck/spitter.xml"
local buckshot = "data/entities/projectiles/deck/buckshot_player.xml"
local radius = { [digger] = 0, [spit] = 60, [buckshot] = 10 }

local function thin_trail(id)
    for _, c in ipairs(EntityGetComponent(id, "ParticleEmitterComponent") or {}) do
        -- Missing flags, emitters that can create actual materials, smoke
        -- and custom trails must retain the exact original behaviour.
        if ComponentGetValue2(c, "emit_cosmetic_particles") == true
            and ComponentGetValue2(c, "emit_real_particles") == false
            and ComponentGetValue2(c, "emitted_material_name") == "spark_yellow"
            and ComponentGetValue2(c, "emission_interval_min_frames") == 1
            and ComponentGetValue2(c, "emission_interval_max_frames") == 2 then
            ComponentSetValue2(c, "emission_interval_max_frames", 6)
            ComponentSetValue2(c, "emission_interval_min_frames", 5)
        end
    end
end

function M.new()
    local last, pressure, sequence = nil, 0, {}
    return function(name, id, frame, fps)
        local normal = radius[name]
        if not normal or not frame then return end
        if not last or frame < last or frame - last > 30 then
            pressure, sequence = 0, {}
        end
        pressure = math.min(60, math.max(0, pressure - 2 * (frame - (last or frame))) + 1)
        last = frame
        sequence[name] = ((sequence[name] or 0) + 1) % 5
        -- Keep the start of each burst, and every fifth bolt of each kind
        -- thereafter at full brightness. Keep all visuals at healthy FPS.
        if pressure <= 20 or not fps or fps >= 50 or fps < 1 or sequence[name] == 1 then return end
        thin_trail(id)
        if normal ~= 0 then
            local light = EntityGetFirstComponent(id, "LightComponent")
            if light and ComponentGetValue2(light, "radius") == normal then
                ComponentSetValue2(light, "radius", 6)
            end
        end
    end
end

return M
