-- Only patch the known failure in the original spiraling projectile script.
-- A remote shooter's entity may no longer exist while its projectile persists.
local M={}
local path="data/scripts/projectiles/spiraling_shot.lua"
local marker="-- EW guard missing spiral shooter"
local needle="local px, py, pr, psx, psy = EntityGetTransform( owner_id )"
function M.patch(src)
    if type(src) ~= "string" or src:find(marker,1,true)
        or not src:find("local angle = 0 - math.atan2( vel_y, vel_x )",1,true)
        or not src:find("psx * 0.33",1,true) then return nil end
    local a,b=src:find(needle,1,true)
    if not a or src:find(needle,b+1,true) then return nil end
    local guarded=marker.."\n\t\tif not owner_id or owner_id == 0 or not EntityGetIsAlive(owner_id) then return end\n\t\t"
        ..needle.."\n\t\tif type(psx) ~= \"number\" or type(vel_x) ~= \"number\" or type(vel_y) ~= \"number\" then return end"
    return src:sub(1,a-1)..guarded..src:sub(b+1)
end
function M.apply()
    if not ModDoesFileExist(path) then return false end
    local patched=M.patch(ModTextFileGetContent(path))
    if not patched then return false end
    ModTextFileSetContent(path,patched)
    print("EW: guarded spiral projectile missing shooter")
    return true
end
return M
