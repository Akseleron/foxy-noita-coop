local M = {}
local base = "mods/quant.ew/files/system/temple_terrain/"
local altar = "data/scripts/biomes/temple_altar.lua"
local gate = dofile_once(base .. "gate.lua")
local pending, count = {}, 0

ModLuaFileAppend(altar, base .. "append.lua")

-- This exact script is the sole real Stevari/Skoude spawner. Its 180-frame
-- interval naturally checks terrain again without creating a second spawner.
-- Fail open after three further scheduled checks if world generation is stalled.
-- The EW guests use a separate purely cosmetic XML, which is untouched.
local spawn_line = 'if tonumber(GlobalsGetValue("STEVARI_DEATHS", 0)) < 3 then'
util.prepend("data/scripts/animals/necromancer_shop_spawn.lua", spawn_line,
    'local foxy_gate = dofile_once("' .. base .. 'gate.lua")\n'
    .. 'if not foxy_gate.guardian_ready(entity_id, pos_x, pos_y) then return end\n'
    .. spawn_line)

local function coord(n)
    return type(n) == "number" and n == n and math.abs(n) <= 1000000
end

util.add_cross_call("ew_foxy_temple_defer_prop", function(name, x, y, ...)
    if not gate.known(name) or not coord(x) or not coord(y) then return false end
    local id = name .. ":" .. x .. ":" .. y
    if pending[id] then return true end
    if count >= 128 then return false end
    pending[id] = { name = name, x = x, y = y, start = GameGetFrameNum(), args = { ... } }
    count = count + 1
    return true
end)

function M.on_world_update()
    if count == 0 then return end
    local now = GameGetFrameNum()
    if now % 6 ~= 0 then return end
    local budget = 8
    for key, p in pairs(pending) do
        -- Fail open after ten seconds rather than withholding a mechanism
        -- forever at an outlying tile. In already generated terrain (even
        -- destroyed/damaged), the normal physics remains entirely in charge.
        if gate.loaded(p.name, p.x, p.y) or now - p.start >= 600 then
            pending[key], count = nil, count - 1
            local w, h, open = unpack(p.args, 1, 3)
            if not coord(w) then w = 0 end
            if not coord(h) then h = 0 end
            util.run_in_new_context("function RegisterSpawnFunction(...) end\n"
                .. "EW_FOXY_TERRAIN_REPLAY = true\n"
                .. "dofile_once(" .. string.format("%q", altar) .. ")\n"
                .. p.name .. "(" .. p.x .. "," .. p.y .. "," .. w .. "," .. h
                .. "," .. tostring(not not open) .. ")")
            budget = budget - 1
            if budget == 0 then break end
        end
    end
end

return M
