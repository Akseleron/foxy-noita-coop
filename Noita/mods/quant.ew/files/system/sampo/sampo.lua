local sampo = {}
local rpc = net.new_rpc_namespace()
local receipt = "foxy.ew.sampo.delivered.v5"
local next_retry = 0

local function world()
    return tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) or 0
end

local function key()
    return "ew_foxy_sampo_v5_" .. world()
end

local function state()
    return GlobalsGetValue(key(), "")
end

local function owned(player)
    for _, ent in ipairs(GameGetAllInventoryItems(player) or {}) do
        if EntityHasTag(ent, "this_is_sampo") then return ent end
    end
end

local function deliver()
    local player = ctx.my_player and ctx.my_player.entity
    if not player or player == 0 or not EntityGetIsAlive(player) or GameHasFlagRun("ew_flag_notplayer_active") then
        return
    end
    if not owned(player) then
        local x, y = EntityGetTransform(player)
        local item = EntityLoad("data/entities/animals/boss_centipede/sampo.xml", x, y)
        if not item or item == 0 then return end
    end
    GlobalsSetValue(key(), "delivered")
    net.send(receipt, world(), true)
end

net.net_handling.mod[receipt] = function(peer, generation)
    if not ctx.is_host and peer == ctx.host_id and ctx.proxy_opt.host_sampo and generation == world() then
        GlobalsSetValue(key(), "delivered")
    end
end

rpc.opts_reliable()
function rpc.spawn_sampo(generation)
    if not ctx.is_host or not ctx.proxy_opt.host_sampo or ctx.run_ended or generation ~= world() then return end
    if state() == "delivered" then
        net.send_to_peer(ctx.rpc_peer_id, receipt, generation, true)
    elseif state() == "" then
        GlobalsSetValue(key(), "pending")
        deliver()
    end
end

function sampo.on_world_update_host()
    if ctx.proxy_opt.host_sampo and not ctx.run_ended and GameGetFrameNum() % 30 == 3 and state() == "pending" then
        deliver()
    end
end

function sampo.on_world_update_client()
    if not ctx.proxy_opt.host_sampo or ctx.run_ended or ctx.proxy_opt.foxy_recovering then return end
    local frame = GameGetFrameNum()
    if frame % 10 ~= 3 then return end
    local status = state()
    if status == "pending" and frame >= next_retry then
        -- A proxy ACK does not prove that the host's Lua was ready.
        next_retry = frame + 120
        rpc.spawn_sampo(world())
    elseif status == "" then
        local player = ctx.my_player and ctx.my_player.entity
        if not player or player == 0 or not EntityGetIsAlive(player) then return end
        local ent = owned(player)
        if ent then
            -- Do not remove the original if local submission fails.
            rpc.spawn_sampo(world())
            next_retry = frame + 120
            GlobalsSetValue(key(), "pending")
            EntityKill(ent)
            -- A recovery reply can contain the newly granted Sampo even
            -- before normal inspection. Send only after deferred removal.
            ctx.my_player.inventory_deferred = true
        end
    end
end

return sampo
