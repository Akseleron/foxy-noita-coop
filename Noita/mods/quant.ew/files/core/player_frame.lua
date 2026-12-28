-- Local route 0x12 and remote route 0x05 carry *only* player_update.
-- A typical frame has no physics bodies. Preserve the exact float and flag
-- bits of Controls and CharacterPos without an RPC envelope or type names.
local ffi = require("ffi")
local bitser = dofile_once("mods/quant.ew/files/lib/bitser.lua")
local wire = dofile_once("mods/quant.ew/files/core/wire_fields.lua")
local Controls, Pos = ffi.typeof("Controls"), ffi.typeof("CharacterPos")
local common = ffi.sizeof(Controls) == 79 and ffi.offsetof(Controls, "has_gamepad") == 76
    and ffi.sizeof(Pos) == 21 and ffi.abi("le")
local ControlArray, PositionArray = ffi.typeof("$[1]", Controls), ffi.typeof("$[1]", Pos)
local floats = ffi.typeof("const float *")
local size = 104
local M = {}

local function fits(n, min, max)
    return type(n) == "number" and n >= min and n <= max and n % 1 == 0
end

local function small(n)
    return fits(n, -128, 127)
end

local function signed(n)
    return n >= 128 and n - 256 or n
end

-- One writer per instance. A button, slot, team or device change must not
-- be coalesced with the following ordinary position by the sender.
function M.writer()
    local out = ffi.new("uint8_t[?]", size)
    local previous, buttons
    return function(input, pos, physics, slot, team)
        if not common or not input or not pos or not ffi.istype(Controls, input) or not ffi.istype(Pos, pos)
            or ffi.typeof(input) == input or ffi.typeof(pos) == pos
            or not physics or next(physics[1]) or next(physics[2])
            or (slot and (not small(slot[2]) or not small(slot[3])))
            or (team ~= nil and not small(team)) then
            previous = nil
            -- Missing components and polymorphs may have extra physics bodies.
            -- The key is fixed; this is never routed as a general Lua message.
            return "\0" .. bitser.dumps({key=0, value={input,pos,physics,slot,team}})
        end
        local flags = 128
        if slot then flags = slot[1] and 131 or 129 end
        if team ~= nil then flags = flags + 4 end
        out[0], out[1], out[2], out[3] = flags, slot and slot[2] or 0, slot and slot[3] or 0, team or 0
        ffi.copy(out + 4, input, 79)
        ffi.copy(out + 83, pos, 21)
        local fields = flags + 256 * out[1] + 65536 * out[2] + 16777216 * out[3]
        local keys = out[80] + 256 * out[81] + 65536 * out[82]
        if previous ~= fields or keys ~= buttons then out[0] = flags + 8 end
        previous, buttons = fields, keys
        return ffi.string(out, size)
    end
end

local function checked(args)
    if type(args) ~= "table" then return end
    local input, pos, physics, slot, team = args[1], args[2], args[3], args[4], args[5]
    if input == nil and pos == nil then return end
    if input ~= nil then
        if type(input) ~= "cdata" or not ffi.istype(Controls, input) or ffi.typeof(input) == input then return end
        local axes = ffi.cast(floats, input)
        for i = 0, 17 do
            if not wire.number(axes[i]) then return end
        end
    end
    if pos ~= nil and (type(pos) ~= "cdata" or not ffi.istype(Pos, pos) or ffi.typeof(pos) == pos
        or not wire.position(pos.x, pos.y) or not wire.position(pos.vel_x, pos.vel_y)) then return end
    if physics ~= nil and (type(physics) ~= "table" or type(physics[1]) ~= "table"
        or type(physics[2]) ~= "table") then return end
    if slot ~= nil and (type(slot) ~= "table" or type(slot[1]) ~= "boolean"
        or not fits(slot[2], -2147483648, 2147483647) or not fits(slot[3], -2147483648, 2147483647)) then return end
    if team ~= nil and not fits(team, -2147483648, 2147483647) then return end
    return args
end

function M.decode(data)
    local flags = data:byte(1)
    if flags == 0 then
        local ok, frame = pcall(bitser.loadsNetwork, data:sub(2))
        if ok and frame.key == 0 then return checked(frame.value) end
        return
    end
    if not common or #data ~= size or flags < 128 or flags > 143 or flags % 4 == 2 then return end
    local has_slot, has_team = flags % 2 == 1, flags % 8 >= 4
    local x, y, team = data:byte(2, 4)
    if (not has_slot and (x ~= 0 or y ~= 0)) or (not has_team and team ~= 0)
        or data:byte(81) > 1 then return end
    local input, pos = ControlArray(), PositionArray()
    local ptr = ffi.cast("const uint8_t *", data)
    ffi.copy(input, ptr + 4, 79)
    ffi.copy(pos, ptr + 83, 21)
    local slot
    if has_slot then slot = {flags % 4 == 3, signed(x), signed(y)} end
    return checked({Controls(input[0]), Pos(pos[0]), nil, slot, has_team and signed(team) or nil})
end

return M
