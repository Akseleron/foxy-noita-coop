local wire = dofile_once("mods/quant.ew/files/core/wire_fields.lua")
local rpc = net.new_rpc_namespace()

ModLuaFileAppend("data/scripts/animals/longleg_pet.lua", "mods/quant.ew/files/system/hamis/append.lua")

local function frame()
    if ctx.my_id == ctx.host_id then
        return GameGetFrameNum()
    else
        return ctx.host_frame_num
    end
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.pet(gid, num, hx, hy)
    if not wire.gid(gid)
        or not wire.number(num) or not wire.position(hx, hy) or not wire.number(hy + num) then return end
    local entity_who_interacted = ctx.rpc_player_data.entity
    if not entity_who_interacted or not EntityGetIsAlive(entity_who_interacted) then return end
    local entity_interacted = ewext.find_by_gid(gid)
    if not entity_interacted or not EntityGetIsAlive(entity_interacted) then return end
    local x, y = EntityGetTransform(entity_interacted)

    edit_component(entity_interacted, "VelocityComponent", function(comp, vars)
        ComponentSetValueVector2(comp, "mVelocity", 0, 0)
    end)

    edit_component(entity_interacted, "CharacterDataComponent", function(comp, vars)
        ComponentSetValueVector2(comp, "mVelocity", 0, 0)
    end)

    edit_component(entity_who_interacted, "VelocityComponent", function(comp, vars)
        ComponentSetValueVector2(comp, "mVelocity", 0, 0)
    end)

    edit_component(entity_who_interacted, "CharacterDataComponent", function(comp, vars)
        ComponentSetValueVector2(comp, "mVelocity", 0, 0)
    end)

    SetRandomSeed(hx, hy + num)
    local rnd = Random(1, 20)

    if rnd ~= 13 then
        GamePlayAnimation(entity_interacted, "pet", 99, "stand", 0)
        EntitySetComponentsWithTagEnabled(entity_interacted, "enabled_if_charmed", false)

        GamePrint("$ui_longleg_love_msg1")
    else
        EntityLoad("data/entities/projectiles/explosion.xml", x, y)

        GamePrint("$ui_longleg_love_msg2")
    end

    GameEntityPlaySound(entity_who_interacted, "pet")
end

util.add_cross_call("ew_pet_hamis", function(x, ent)
    if x ~= ctx.my_player.entity then return end
    local hx, hy = EntityGetTransform(ent)
    local gid
    for _, v in ipairs(EntityGetComponent(ent, "VariableStorageComponent") or {}) do
        if ComponentGetValue2(v, "name") == "ew_gid_lid" then
            gid = v
            break
        end
    end
    if gid ~= nil then
        rpc.pet(ComponentGetValue2(gid, "value_string"), frame() or GameGetFrameNum(), hx, hy)
    end
end)

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.run_fungus(file, x, y)
    if file ~= "data/entities/projectiles/fungus_explosion.xml"
        and file ~= "data/entities/projectiles/fungus_big_explosion.xml" then return end
    if wire.position(x, y) then EntityLoad(file, x, y) end
end

util.add_cross_call("ew_run_fungus", function(file, x, y)
    rpc.run_fungus(file, x, y)
end)

return {}
