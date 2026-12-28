-- Only edit the active in-memory scripts from the tested game installation.
-- The flight equations, execution order, RNG, and every velocity write stay
-- in the game's own code. Unknown versions and other mods keep their helpers.
local M = {}
local utility = "data/scripts/lib/utilities.lua"
local base = "data/scripts/projectiles/"
local supported = {
    horizontal_arc = {381, 1186083289, 1574323968},
    orbit_shot = {1153, 2121457420, 1708499732},
    spiraling_shot = {869, 496600009, 1656698893},
}
-- Compatibility fingerprints, not an authentication mechanism.
local function recognized(text, expected)
    if type(text) ~= "string" or #text ~= expected[1] then return false end
    local a, b = 0, 0
    for i = 1, #text do
        local c = text:byte(i)
        a = (a * 131 + c) % 2147483647
        b = (b * 65599 + c) % 2147483647
    end
    return a == expected[2] and b == expected[3]
end

local function original(path, expected)
    if not ModDoesFileExist(path) or #(ModLuaFileGetAppends(path) or {}) > 0 then return end
    local text = ModTextFileGetContent(path)
    if recognized(text, expected) then return text end
end

local callback = [=[edit_component%s*%(%s*entity_id%s*,%s*["']VelocityComponent["']%s*,%s*function%s*%(%s*([%w_]+)%s*,%s*vars%s*%)]=]
local velocity = [=[local%s+vel_x%s*,%s*vel_y%s*=%s*ComponentGetValueVector2%s*%(%s*comp%s*,%s*["']mVelocity["']%s*%)]=]

function M.rewrite(name, text)
    if not supported[name] then return end
    local a, b, handle = text:find(callback)
    if not a or text:find(callback, b+1) then return end
    local c, d = text:find("end%s*%)", b+1)
    if not c or text:find("end%s*%)", d+1) then return end
    local body = text:sub(b+1, c-1)
    -- These callbacks never use edit_component's temporary property map.
    if body:find("%f[%w_]vars%f[^%w_]") then return end
    local start = text:sub(1, a-1)
    local n
    if name == "orbit_shot" then
        -- Both axes are assigned by the original orbit equation before
        -- use, independently of the velocity from the previous modifier.
        body, n = body:gsub(velocity, "local vel_x, vel_y")
    else
        local names = name == "horizontal_arc" and "pos_x%s*,%s*pos_y" or "x%s*,%s*y"
        -- Keep the shooter's transform, which affects the spiral direction.
        start, n = start:gsub("local%s+"..names.."%s*=%s*EntityGetTransform%s*%(%s*entity_id%s*%)", "")
    end
    if n ~= 1 then return end
    -- Use the same validity check and first enabled component as utilities.
    return start .. "do\nlocal " .. handle
        .. " = is_valid_entity(entity_id) and EntityGetFirstComponent(entity_id, 'VelocityComponent')\n"
        .. "if " .. handle .. " then\n" .. body .. "\nend\nend" .. text:sub(d+1)
end

function M.apply()
    if not ModLuaFileGetAppends or not original(utility, {29726, 1888398366, 129026732}) then return 0 end
    local total = 0
    for name, signature in pairs(supported) do
        local path = base .. name .. ".lua"
        local src = original(path, signature)
        local replacement = src and M.rewrite(name, src)
        if replacement then
            ModTextFileSetContent(path, replacement)
            total = total + 1
        end
    end
    return total
end

return M
