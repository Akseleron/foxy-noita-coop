-- Optional virtual-file guard for the known Megumin - Player workshop skin.
-- No Workshop files are written; other skins and unrecognized script versions
-- are untouched. Its original visibility changes continue for valid sprites.
local M = {}
local path = "data/scripts/invisibility_fix.lua"
local marker = "-- EW guarded Megumin invisibility compatibility"
local original_player = "local player = get_players()[1]"
local original_invis = 'local is_invisible = ComponentGetValue2( invis_effect, "mInvisible")'
local player_guard = [=[-- EW guarded Megumin invisibility compatibility
local player = (get_players() or {})[1]
if not player or player == 0 or not EntityGetIsAlive(player) then return end
-- These locals shadow the APIs only inside this skin script. Heart/ghost
-- player replacements intentionally have no Megumin-only sprite components.
local ew_first_component = EntityGetFirstComponent
local function EntityGetFirstComponent(ent, ...)
    if not ent or ent == 0 or not EntityGetIsAlive(ent) then return nil end
    return ew_first_component(ent, ...)
end
local ew_set_value2 = ComponentSetValue2
local function ComponentSetValue2(comp, ...)
    if comp and comp ~= 0 then return ew_set_value2(comp, ...) end
end
local ew_set_value = ComponentSetValue
local function ComponentSetValue(comp, ...)
    if comp and comp ~= 0 then return ew_set_value(comp, ...) end
end]=]
local visibility_guard = [=[local is_invisible
if invis_effect and invis_effect ~= 0 then
    is_invisible = ComponentGetValue2(invis_effect, "mInvisible")
    if is_invisible == true or is_invisible == 1 then is_invisible = "1"
    elseif is_invisible == false or is_invisible == 0 then is_invisible = "0" end
end]=]
local function replace_literal(src, needle, replacement)
    local first, last = src:find(needle, 1, true)
    if not first or src:find(needle, last + 1, true) then return nil end
    return src:sub(1, first - 1) .. replacement .. src:sub(last + 1)
end
function M.patch(source)
    if type(source) ~= "string" or source:find(marker, 1, true)
        or not source:find('ModSettingGet("megumin.HAT_TOGGLE")', 1, true)
        or not source:find('ModSettingGet("megumin.CAPE_TOGGLE")', 1, true)
        or not source:find('"copy_hat_fix"', 1, true) then return nil end
    local patched = replace_literal(source, original_player, player_guard)
    if not patched then return nil end
    return replace_literal(patched, original_invis, visibility_guard)
end
function M.apply()
    if not ModIsEnabled("megumin") or not ModDoesFileExist(path) then return false end
    local patched = M.patch(ModTextFileGetContent(path))
    if not patched then return false end
    ModTextFileSetContent(path, patched)
    print("EW: guarded optional Megumin skin invisibility callback")
    return true
end
return M
