local bitser = dofile_once("mods/quant.ew/files/lib/bitser.lua")
local hex_table = dofile_once("mods/quant.ew/files/lib/hex.lua")

local net_handling = dofile_once("mods/quant.ew/files/core/net_handling.lua")
local net = {}

net.net_handling = net_handling

-- Only catalogues and transactions whose identity belongs to a map.
-- Gold income, inventory, skins and player commands remain run-scoped.
local map_keys = {}
function net.map_messages(...)
    for i = 1, select("#", ...) do
        map_keys[select(i, ...)] = true
    end
end

local function map_number()
    return dofile_once("mods/quant.ew/files/core/map_scope.lua").current()
end

-- Each opted-in RPC carries a single small integer in the array part of
-- its existing Bitser table. A receiver always dispatches by key, never
-- by this hint. The proxy uses it only for ordering recent datagrams.
local topics = {
    send_status = 1,
    send_money_and_ingestion = 2,
    update_fps = 3,
    send_effects = 4,
    send_present_stains = 5,
    send_mutations = 6,
}
local snapshot_keys, registered = {}, {}

local function encode_message(key, value, reliable)
    local body = {key = key, value = value}
    if not reliable and snapshot_keys[key] then body[1] = snapshot_keys[key] end
    if map_keys[key] then
        local n = map_number()
        if n > 0 then body.map = n end
    end
    return bitser.dumps(body)
end

local string_split = util.string_split

net._rpc_inner = {
    rpcs = {},
    opts = {},
}
net.rpc = {}
net.connect_failed = false
net.connection_lost = false

local rpc_inner = net._rpc_inner

local rpc_base = {}
local player_codec, player_key
local directed = setmetatable({}, { __mode = "k" })
local reports = setmetatable({}, { __mode = "k" })
local introductions = setmetatable({}, { __mode = "k" })

-- Numeric, reliable point-to-point queries. This never grants a local
-- echo to an unicast or changes a handler's existing broadcast contract.
function rpc_base.opts_intro()
    rpc_inner.opts.intro = true
end

function rpc_base.opts_snapshot()
    rpc_inner.opts.snapshot = true
end

function rpc_base.opts_player_frame()
    rpc_inner.opts.player_frame = true
end

function rpc_base.opts_reliable()
    rpc_inner.opts.reliable = true
end

-- Also call rpc on client who initiated it.
function rpc_base.opts_everywhere()
    rpc_inner.opts.everywhere = true
end

function rpc_base:create_var(name, cb_fn)
    local var = {}
    local rpc_name = "_set_var_" .. name
    var.values = {}
    var.prev_values = {}
    self.opts_reliable()
    self.opts_everywhere()
    self[rpc_name] = function(new_value)
        var.prev_values[ctx.rpc_peer_id] = var.values[ctx.rpc_peer_id]
        var.values[ctx.rpc_peer_id] = new_value
        if cb_fn ~= nil then
            cb_fn(new_value)
        end
    end
    local set_rpc = self[rpc_name]
    function var.set(new_value)
        if new_value ~= var.values[ctx.my_id] then
            set_rpc(new_value)
        end
    end
    ctx.add_hook("on_should_send_updates", "net_vars", function()
        set_rpc(var.values[ctx.my_id])
    end)
    return var
end

-- An incoming RPC may synchronously trigger another opts_everywhere RPC.
-- Keep its original sender visible to the outer handler, also on failure.
local function invoke_rpc(fn, peer, player, ...)
    local outer_peer, outer_player = ctx.rpc_peer_id, ctx.rpc_player_data
    ctx.rpc_peer_id, ctx.rpc_player_data = peer, player
    local ok, err = xpcall(fn, debug.traceback, ...)
    ctx.rpc_peer_id, ctx.rpc_player_data = outer_peer, outer_player
    if not ok then error(err, 0) end
end

-- A table length is not an argument count when an optional value is
-- absent in the middle. Preserve the existing dense encoding exactly.
-- LuaJIT allows fewer formal parameters than this ceiling. Bound varargs
-- from the wire before unpacking, including plain dense arrays.
local max_rpc_args = 256
local function pack_args(...)
    local args, count = { ... }, select("#", ...)
    assert(count <= max_rpc_args, "too many RPC arguments")
    for i = 1, count do
        if args[i] == nil then
            args.n = count
            break
        end
    end
    return args
end

local rpc_meta = {
    __newindex = function(t, k, v)
        if not t._ew_no_numeric_slot then
            table.insert(rpc_inner.rpcs, v)
        end
        local index = #rpc_inner.rpcs
        if t._ew_id ~= nil then
            index = t._ew_id .. t._ew_index
            t._ew_index = t._ew_index + 1
            print("Created API rpc: " .. index)
        end
        local reliable = rpc_inner.opts.reliable == true
        local everywhere = rpc_inner.opts.everywhere == true
        local player_frame = rpc_inner.opts.player_frame
        if rpc_inner.opts.snapshot then
            local topic = topics[k]
            assert(topic and not registered[topic] and type(index) == "number"
                and not reliable and not player_frame, "invalid state snapshot registration")
            snapshot_keys[index], registered[topic] = topic, true
        end
        if player_frame then
            assert(k == "player_update" and type(index) == "number" and not reliable and not everywhere and not player_key)
            player_key = index
            player_codec = dofile_once("mods/quant.ew/files/core/player_frame.lua")
            local write = player_codec.writer()
            rawset(t, k, function(...)
                net.send_internal(write(...), 18, false)
            end)
        else
            rawset(t, k, function(...)
                net.send(index, pack_args(...), reliable)
                if everywhere then
                    invoke_rpc(v, ctx.my_id, ctx.my_player, ...)
                end
            end)
            if rpc_inner.opts.intro then
                assert(reliable and type(index) == "number"
                    and (k == "send_name" or k == "update_time"), "invalid introduction RPC")
                introductions[rawget(t, k)] = index
            end
            if t._ew_id and reliable and everywhere then
                directed[rawget(t, k)] = { key = index, handler = v }
            elseif t._ew_id and reliable then
                reports[rawget(t, k)] = index
            end
        end
        net_handling.mod[index] = function(peer_id, args)
            if peer_id == nil or type(args) ~= "table" then return end
            local player = player_fns.peer_get_player_data(peer_id)
            if player then
                if player_frame then
                    -- Slots and teams follow a frequently absent physics value.
                    invoke_rpc(v, peer_id, player, unpack(args, 1, 5))
                else
                    local count = args.n
                    if count == nil then
                        count = #args
                    elseif type(count) ~= "number" or count < 1 or count % 1 ~= 0 or count < #args then
                        return
                    end
                    if count > max_rpc_args then return end
                    invoke_rpc(v, peer_id, player, unpack(args, 1, count))
                end
            end
        end
        rpc_inner.opts = {}
    end,
    __index = rpc_base,
}

function net.new_rpc_namespace()
    local ret = {}
    setmetatable(ret, rpc_meta)
    return ret
end

function net.new_rpc_namespace_with_id(id, no_numeric_slot)
    local ret = {}
    ret._ew_no_numeric_slot = no_numeric_slot == true
    ret._ew_id = id
    ret._ew_index = 0
    setmetatable(ret, rpc_meta)
    return ret
end

local function handle_message(msg)
    local msg_decoded
    local source = msg:byte(1)
    if source == 2 then
        local msg_l = string.sub(msg, 2)
        -- One framed proxy_opt name value can contain literal spaces.
        -- Do not tokenize arbitrary nickname bytes as separate arguments.
        local name = msg_l:match("^proxy_opt name (.*)$")
        if name then
            msg_decoded = { kind = "proxy", key = "proxy_opt", value = "name", value2 = name }
        else
            local res = string_split(msg_l, " ")
            msg_decoded = {
                kind = "proxy",
                key = res[1],
                value = res[2],
                value2 = res[3],
            }
        end
    elseif source == 1 or source == 4 or source == 5 then
        local skin_asset = source == 4
        if #msg < 10 then return end
        local peer_id_b = { string.byte(msg, 2, 2 + 8 - 1) }
        local peer_id = ""
        for _, b in ipairs(peer_id_b) do
            peer_id = hex_table[b + 1] .. peer_id
        end

        local msg_l = string.sub(msg, 2 + 8)
        if source == 5 then
            if not player_codec or not ctx.ready or ctx.run_ended then return end
            -- Check before decoding or looking up a player. The normal RPC
            -- lookup can create a replica even when the old body is gone.
            if ctx.foxy_await_welcome and ctx.foxy_await_welcome[peer_id] then return end
            local ok, args = pcall(player_codec.decode, msg_l)
            if ok and args then util.tpcall(net_handling.mod[player_key], peer_id, args) end
            return
        end
        local success, item = pcall(bitser.loadsNetwork, msg_l)
        if success and type(item) == "table" then
            if item.key == player_key then return end
            if map_keys[item.key] and (item.map or 0) ~= map_number() then return end
            if skin_asset and item.key ~= "foxy.ew.skin.v1.asset" then return end
            msg_decoded = {
                kind = "mod",
                peer_id = peer_id,
                key = item.key,
                value = item.value,
            }
        elseif not success then
            print("Could not deserialize: " .. tostring(item))
        end
    elseif string.byte(msg, 1, 1) == 3 then
        msg_decoded = {
            kind = "proxy",
            peer_id = nil,
            key = string.byte(msg, 2, 2),
            value = string.sub(msg, 3),
        }
    else
        print("Unknown msg")
    end
    if
        msg_decoded ~= nil
        and net_handling[msg_decoded.kind] ~= nil
        and net_handling[msg_decoded.kind][msg_decoded.key] ~= nil
        and (not ctx.run_ended or msg_decoded.key == "join_notify")
        and (ctx.ready or msg_decoded.kind ~= "mod")
    then
        util.tpcall(
            net_handling[msg_decoded.kind][msg_decoded.key],
            msg_decoded.peer_id,
            msg_decoded.value,
            msg_decoded.value2
        )
    end
end

-- Only a completed local Ready establishes the identities for this window.
local guest_id, host_id
local function peer_id(id)
    return type(id) == "string" and #id == 16 and id:match("^%x+$")
end

function net.admitted_guest_body()
    if not guest_id or ctx.my_id ~= guest_id or ctx.host_id ~= host_id or ctx.is_host ~= false
        or not ctx.ready or ctx.run_ended or ctx.biome_pending or not ctx.my_player
        or ctx.my_player.peer_id ~= guest_id or not ctx.players or ctx.players[guest_id] ~= ctx.my_player then return end
    local e = ctx.my_player.entity
    if not e or e == 0 or e == GameGetWorldStateEntity() or (ctx.recovery_guard_body and ctx.recovery_guard_body ~= e)
        or not EntityGetIsAlive(e) or EntityHasTag(e, "ew_client") or EntityHasTag(e, "ew_notplayer")
        or EntityHasTag(e, "heart_statue") or GameHasFlagRun("ew_flag_notplayer_active")
        or GameHasFlagRun("ending_game_completed") or GameHasFlagRun("ew_kill_player") then return end
    return e
end

local function report_disconnect()
    -- The writer can fail in a DES callback before recv returns the rebind
    -- flag. A terminal bridge can never confirm this window again, even
    -- when the proxy closed without sending a recovery flag.
    net.detached_body = net.admitted_guest_body()
    local ru = GameTextGetTranslatedOrNot("$current_language") == "русский"
    if net.detached_body then
        GamePrintImportant(ru and "Закройте это окно Noita" or "Close this Noita window",
            ru and "Связь с прокси потеряна. После подключения запустите игру из прокси."
                or "Proxy disconnected. Launch again from the proxy after reconnecting.")
    else
        GamePrint(ru and "EW: связь с прокси прервана. Перезапустите Noita через прокси в нужном лобби."
            or "EW: connection to proxy lost. Restart Noita through the proxy in the intended lobby.")
    end
end

local function reader_stopped(msg)
    return msg:find("Error in rust call: Channel disconnected", 1, true)
        or msg:find("Error in rust call: Couldn't receive the length from stream", 1, true)
        or msg:find("Error in rust call: Couldn't read message body", 1, true)
        or msg:find("Error in rust call: Failed to decode message body", 1, true)
        or msg:match("Error in rust call: Message length %d+ exceeds the maximum of %d+")
end

-- Only a stopped reader or a terminal writer failure ends this bridge.
-- A busy nested call or a frame rejected before writing is still retryable.
local bridge_error
local function native_failure(msg, reading)
    if not bridge_error and type(msg) == "string"
        and (msg:find("Error in rust call: Local bridge writer closed", 1, true)
            or (reading and reader_stopped(msg))) then
        bridge_error = msg
        net.connect_failed = true
        net.connection_lost = true
        -- Even if the UI has already shut down, preserve the original error.
        pcall(report_disconnect)
    end
    error(bridge_error or msg, 0)
end

local function send_native(bytes)
    -- Never report success to a transaction after its writer has stopped.
    if bridge_error then error(bridge_error, 0) end
    local ok, err = pcall(ewext.netmanager_send, bytes)
    if not ok then native_failure(err) end
end

function net.update()
    while not net.connect_failed do
        local ok, msg = pcall(ewext.netmanager_recv)
        if not ok then native_failure(msg, true) end
        -- DES can synchronously run a Lua callback that catches a failed
        -- send. Stop before dispatching another event or flushing again.
        if net.connect_failed then return end
        if msg == nil then
            local flushed, err = pcall(ewext.netmanager_flush)
            if not flushed then native_failure(err) end
            return
        end
        handle_message(msg)
    end
end

function net.init()
    guest_id, host_id = nil, nil
    local ok, res = util.tpcall(ewext.netmanager_connect)
    if not ok then
        net.connect_failed = true
        return
    end
    for _, opt in ipairs(res) do
        handle_message(opt)
    end
    if ctx.is_host == false and peer_id(ctx.my_id) and peer_id(ctx.host_id) and ctx.my_id ~= ctx.host_id then
        guest_id, host_id = ctx.my_id, ctx.host_id
    end
end

local DEST_PROXY = 1
local DEST_BROADCAST = 2
local DEST_PROXY_BIN = 3
local DEST_FLAGS = 0

local MOD_RELIABLE = 4 -- 0b101

function net.send_internal(msg, dest, reliable)
    if reliable then
        dest = dest + MOD_RELIABLE
    end
    send_native(string.char(dest) .. msg)
end

function net.send_flags(flags)
    local dest = DEST_FLAGS + MOD_RELIABLE
    send_native(string.char(dest) .. flags)
end

function net.send(key, value, reliable)
    local encoded_msg = encode_message(key, value, reliable)
    net.send_internal(encoded_msg, DEST_BROADCAST, reliable)
end

function net.estimate_rpc_size(message)
    local encoded_msg = bitser.dumps({
        key = 42,
        value = message,
    })
    return string.len(encoded_msg)
end

-- Keep the low route and reliability bits stable. Bit 3 identifies an
-- explicitly addressed mod message and is followed by 16 ASCII hex digits.
-- Never turn an invalid recipient into a broadcast.
function net.send_to_peer(peer, key, value, reliable)
    if type(peer) ~= "string" or #peer ~= 16 or not peer:match("^%x+$") then return false end
    local payload = encode_message(key, value, reliable)
    net.send_internal(peer .. payload, DEST_BROADCAST + 8, reliable)
    return true
end

-- Only an asset value goes through the interruptible transfer path. No
-- remote field can select another handler, or create a numeric RPC here.
function net.send_skin_asset(peer, value)
    if type(value) ~= "table" then return false end
    local payload = bitser.dumps({key = "foxy.ew.skin.v1.asset", value = value})
    if #payload > 1024 * 1024 then return false end
    local route = DEST_BROADCAST + 32
    if peer ~= nil then
        if type(peer) ~= "string" or #peer ~= 16 or not peer:match("^%x+$") then return false end
        payload = peer .. payload
        route = route + 8
    end
    net.send_internal(payload, route, true)
    return true
end

function net.send_to_host(key, value, reliable)
    return net.send_to_peer(ctx.host_id, key, value, reliable)
end

-- An exchange of existing state is between the participants involved.
-- Initial announcements and genuine changes still use the normal RPC.
function net.rpc_intro(peer, fn, ...)
    local key = introductions[fn]
    if not key or peer == ctx.my_id then return false end
    return net.send_to_peer(peer, key, pack_args(...), true)
end

-- A named reliable report without local execution can only be sent to a
-- remote host. Do not grant the local echo or peer selection of rpc_to.
function net.rpc_report(fn, ...)
    local key = reports[fn]
    if not key or ctx.is_host or not ctx.host_id or ctx.my_id == ctx.host_id then return false end
    return net.send_to_host(key, pack_args(...), true)
end

-- Only registered, named reliable callbacks with an explicit local echo
-- can be addressed this way. Preserve nil argument positions and the
-- nested RPC sender without broadcasting a private command or its reply.
function net.rpc_to(peer, fn, ...)
    local dest = directed[fn]
    if not dest or not peer then return false end
    if peer == ctx.my_id then
        invoke_rpc(dest.handler, peer, ctx.my_player, ...)
        return true
    end
    return net.send_to_peer(peer, dest.key, pack_args(...), true)
end

function net.proxy_send(key, value)
    net.send_internal(key .. " " .. value, DEST_PROXY)
end

function net.proxy_bin_send(key, value)
    send_native(string.char(DEST_PROXY_BIN, key) .. value)
end

function net.proxy_notify_game_over()
    -- The duel timer and the all-dead path may finish on the same tick.
    -- Only the host proxy can advance the run. A failed send is retryable.
    if not ctx.is_host or ctx.game_over_notified then return end
    -- Bind the local bridge notification to the same world as the vote.
    local seed=tonumber(StatsGetValue("world_seed"))
    local run=tonumber(ctx.proxy_opt.world_num)
    local generation=tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) or 0
    if not seed or seed<1 or seed>4294967295 or seed%1~=0
        or not run or run<0 or run>65535 or run%1~=0
        or generation<0 or generation>65535 or generation%1~=0 then
        print("Foxy EW: missing run identity, automatic end not sent")
        return false
    end
    net.proxy_send("game_over", string.format("2 %.0f %d %d",seed,run,generation))
    ctx.game_over_notified = true
end

function net.send_player_inventory(inventory_state, spells)
    net.send("inventory", { inventory_state, spells }, true)
end

function net.send_player_perks(perk_data)
    net.send("perks", perk_data, true)
end

function net.send_welcome()
    net.send("welcome", nil, true)
end

function net.send_fire(fire_info)
    net.send("fire", fire_info, true)
end

return net
