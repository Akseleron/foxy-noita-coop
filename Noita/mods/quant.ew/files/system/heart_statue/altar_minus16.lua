local original_spawn = spawn_hp
local enqueue = dofile("mods/quant.ew/files/system/heart_statue/revive_queue.lua")
function spawn_hp(x,y,...)
    original_spawn(x,y,...)
    enqueue(x-16,y,6)
end
