local map_scope = dofile_once("mods/quant.ew/files/core/map_scope.lua")
-- The engine-backed queue is shared by item, biome and mod script states.
return function(x,y,kind)
    if type(x) ~= "number" or type(y) ~= "number" or x ~= x or y ~= y
        or math.abs(x) >= 1000000 or math.abs(y) >= 1000000 then return end
    local key = "ew_foxy_revive_" .. map_scope.tag() .. "pickup_queue_v2"
    local q = GlobalsGetValue(key, "")
    if #q < 16384 then GlobalsSetValue(key,q..math.floor(x+0.5)..","..math.floor(y+0.5)..","..kind..";") end
end
