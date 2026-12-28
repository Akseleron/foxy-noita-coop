-- A full run can visit the same coordinates on several vanilla maps.
-- Keep generation zero byte-for-byte compatible with existing saves.
-- Consult the engine in every script state, including item pickup scripts.
local M = {}

function M.current()
    return tonumber(SessionNumbersGetValue and SessionNumbersGetValue("NEW_GAME_PLUS_COUNT") or 0) or 0
end

function M.tag()
    local n = M.current()
    return n > 0 and ("ng" .. n .. "_") or ""
end

return M
