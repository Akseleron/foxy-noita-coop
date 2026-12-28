local gate = dofile_once("mods/quant.ew/files/system/temple_terrain/gate.lua")
local function protect(original, name)
    if type(original) ~= "function" then return original end
    return function(x, y, ...)
        if EW_FOXY_TERRAIN_REPLAY or gate.loaded(name, x, y) then
            return original(x, y, ...)
        end
        if not CrossCall("ew_foxy_temple_defer_prop", name, x, y, ...) then
            return original(x, y, ...)
        end
    end
end
spawn_motordoor = protect(spawn_motordoor, "spawn_motordoor")
spawn_pressureplate = protect(spawn_pressureplate, "spawn_pressureplate")
spawn_worm_deflector = protect(spawn_worm_deflector, "spawn_worm_deflector")
