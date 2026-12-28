local wire = dofile_once("mods/quant.ew/files/core/wire_fields.lua")
local rpc = net.new_rpc_namespace()

ModLuaFileAppend("data/scripts/items/gold_orb.lua", "mods/quant.ew/files/system/shiny_orb/append.lua")

ModLuaFileAppend("data/scripts/items/gold_orb_greed.lua", "mods/quant.ew/files/system/shiny_orb/append_greed.lua")

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.kicked_orb(gid, rx, ry, greed)
    if not wire.gid(gid)
        or not wire.position(rx, ry) or type(greed) ~= "boolean" then return end
    local entity_id = ewext.find_by_gid(gid)
    if not entity_id or not EntityGetIsAlive(entity_id) then return end
    local seed, updated, before_drop, before_kick = SetRandomSeed, GetUpdatedEntityID, drop, kick
    -- The vanilla scripts install global callbacks. Never leave the game
    -- pointing at an old entity or force later rolls to use the orb seed.
    SetRandomSeed = function() seed(rx, ry) end
    GetUpdatedEntityID = function() return entity_id end
    drop = nil
    local ok, err = xpcall(function()
        dofile(greed and "data/scripts/items/gold_orb_greed.lua" or "data/scripts/items/gold_orb.lua")
        drop()
    end, debug.traceback)
    SetRandomSeed, GetUpdatedEntityID, drop, kick = seed, updated, before_drop, before_kick
    if not ok then error(err, 0) end
end

util.add_cross_call("ew_kicked_orb", function(entity, entity_who_kicked, greed)
    if entity_who_kicked ~= ctx.my_player.entity then
        return
    end
    local x, y = EntityGetTransform(entity)
    local gid
    for _, v in ipairs(EntityGetComponent(entity, "VariableStorageComponent") or {}) do
        if ComponentGetValue2(v, "name") == "ew_gid_lid" then
            gid = v
            break
        end
    end
    if gid ~= nil then
        rpc.kicked_orb(ComponentGetValue2(gid, "value_string"), x + entity, y - GameGetFrameNum(), greed)
    end
end)

return {}
