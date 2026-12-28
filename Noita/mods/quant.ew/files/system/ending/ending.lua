local rpc = net.new_rpc_namespace()

local module = {}

util.replace_text_in(
    "data/entities/animals/boss_centipede/sampo.xml",
    "data/entities/animals/boss_centipede/ending/sampo_start_ending_sequence.lua",
    "mods/quant.ew/files/system/ending/ending_sequence.lua"
)
ModLuaFileAppend(
    "data/entities/animals/boss_centipede/boss_centipede_before_fight.lua",
    "mods/quant.ew/files/system/ending/update_fix.lua"
)
ModLuaFileAppend(
    "data/entities/animals/boss_centipede/boss_centipede_update.lua",
    "mods/quant.ew/files/system/ending/update_fix.lua"
)
util.replace_text_in("data/entities/animals/boss_centipede/boss_centipede_shield.lua", "player_unit", "ew_peer")

-- Only vanilla may decide whether using the Sampo ends the run or changes
-- the map. Do not clear the proxy while the old world is still simulating.
local doing
local function generation()
    return tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) or 0
end

function module.on_world_initialized()
    local current = generation()
    -- Zero is a real identity too. A new game must not consume the host's
    -- saved NG+ streams while waiting for a transition that happened offline.
    if not net.connect_failed and not doing and not ctx.biome_pending then
        net.proxy_send("biome_loaded", current)
    end
end

function net.net_handling.proxy.biome_ready(_, value)
    local current = tonumber(value)
    if not current or current ~= ctx.biome_pending or current ~= generation() then return end
    ctx.hook.on_biome_ready()
    ctx.biome_pending = nil
    print("EW entered NG+ map " .. current)
end

local function coordinate(n)
    return type(n) == "number" and math.abs(n) < 10000000
end

local function float()
    local character_data = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "CharacterDataComponent")
    if character_data then ComponentSetValue2(character_data, "mVelocity", 0, -40) end
end

rpc.opts_reliable()
rpc.opts_everywhere()
function rpc.gather_and_do_ending(x, y, sx, sy, world)
    if ctx.run_ended or world ~= generation() or doing == world or ctx.biome_pending then return end
    if not (coordinate(x) and coordinate(y) and coordinate(sx) and coordinate(sy)) then return end
    doing = world
    local died = false
    if EntityHasTag(ctx.my_player.entity, "ew_notplayer") then
        died = true
        local damage = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "DamageModelComponent")
        if damage ~= nil then
            ComponentSetValue2(damage, "ui_report_damage", false)
            ComponentSetValue2(damage, "hp", 2 ^ -38)
        end
        EntityInflictDamage(
            ctx.my_player.entity,
            1000000,
            "DAMAGE_CURSE",
            "revive",
            "NONE",
            0,
            0,
            GameGetWorldStateEntity()
        )
    end
    async(function()
        if died then
            wait(40)
        end
        if ctx.run_ended or generation() ~= world then return end
        EntitySetTransform(ctx.my_player.entity, x, y)

        local entity = EntityCreateNew("totally_sampo")
        EntitySetTransform(entity, sx, sy)

        wait(10)
        EntitySetTransform(ctx.my_player.entity, x, y)
        wait(10)
        EntitySetTransform(ctx.my_player.entity, x, y)
        wait(10)

        EntitySetTransform(ctx.my_player.entity, x, y)
        float()

        -- Emulate the following script being called from LuaComponent
        local old_updated = GetUpdatedEntityID
        function GetUpdatedEntityID()
            return entity
        end

        local ok, err = pcall(dofile, "data/entities/animals/boss_centipede/ending/sampo_start_ending_sequence.lua")
        GetUpdatedEntityID = old_updated
        local current = generation()
        if current == world + 1 then
            -- Pause until the ordered TCP reply. The bridge can still consume
            -- player RPCs while discarding old entities and terrain.
            ctx.biome_pending = current
            -- All requests here concern a specific Wang callback on the old
            -- map. Do not retain coroutines after retiring their responses.
            net.net_handling.pending_requests = {}
            ewext.retire_biome()
            net.proxy_send("reset_world", current)
            ewext.netmanager_flush()
        end
        if not ok then
            doing = nil
            error(err, 0)
        end
    end)
end

util.add_cross_call("ew_ending_sequence", function(sx, sy, sampo_ent)
    if doing == generation() or ctx.biome_pending or ctx.run_ended then return end
    EntityKill(sampo_ent)
    local x, y = EntityGetTransform(ctx.my_player.entity)
    rpc.gather_and_do_ending(x, y, sx, sy, generation())
end)

return module
