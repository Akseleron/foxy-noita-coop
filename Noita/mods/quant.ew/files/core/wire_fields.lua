-- Validate network values before passing them to a game component or FFI.
local M = {}

function M.number(n)
    return type(n) == "number" and n > -3.4e38 and n < 3.4e38
end

function M.position(x, y)
    return M.number(x) and M.number(y) and math.abs(x) < 2147483648 and math.abs(y) < 2147483648
end

-- Keep all 64 bits. Converting strings to a Lua number loses low bits.
function M.gid(s)
    return type(s) == "string" and #s <= 20 and s:match("^%d+$") ~= nil
        and (#s < 20 or s <= "18446744073709551615")
end

return M
