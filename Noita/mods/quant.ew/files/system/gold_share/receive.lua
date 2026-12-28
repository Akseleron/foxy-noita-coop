-- Shared loot income, independent wallets. Every peer may collect its own
-- physical copy once; each distinct personal collection pays all wallets.
local M = {}
local path = "mods/quant.ew/files/system/gold_share/"
local req_key, grant_key, spawn_key = "foxy.ew.gold.req.v4", "foxy.ew.gold.grant.v4", "foxy.ew.gold.spawn.v4"
local snapshot_key = "foxy.ew.gold.income.v4"
local host_total_key, seen_total_key = "ew_foxy_gold_host_income_v4", "ew_foxy_gold_seen_income_v4"
local max_delta = 9007199254740991
-- Keep the vanilla EW replication cadence. A credited wallet is local state
-- and should not wait for that clock, especially at a low game frame rate.
-- The hint is transient, the balance remains in Globals until a valid form
-- actually consumes it. Periodic sampling still retries unsupported forms.
local credit_ready = false
function M.wallet_tick(frame)
    local publish = frame % 37 == 9
    local update = credit_ready or publish
    credit_ready = false
    return update, publish
end
if not ctx.proxy_opt.share_gold then
    function M.apply() end
    function M.tick() end
    function M.welcome() end
    function M.initialize() return true end
    return M
end

local function valid_num(x)
    return type(x) == "number" and x == x and x > -math.huge and x < math.huge
end
local function valid_delta(x)
    return valid_num(x) and x > 0 and x <= max_delta and x % 1 == 0
end
local function valid_id(id)
    return type(id) == "string" and #id > 0 and #id <= 160 and string.match(id, "^[%w:_-]+$") ~= nil
end
local function valid_peer(peer)
    return type(peer) == "string" and #peer > 0 and #peer <= 64
        and string.match(peer, "^[%w_-]+$") ~= nil
end
local function claim_key(peer, id) return "ew_foxy_gold_claim_v3_" .. peer .. ":" .. id end
local function old_claim_key(id) return "ew_foxy_gold_claim_v2_" .. id end
local function epoch()
    local seed = tonumber(StatsGetValue("world_seed")) or 0
    local world_num = tonumber(ctx.proxy_opt.world_num) or 0
    return string.format("%.0f:%.0f", seed, world_num)
end
local function epoch_key(base) return base .. "_" .. epoch() end
local function pending_key() return epoch_key("ew_foxy_gold_pending_v4") end
local function wallet_pending()
    return tonumber(GlobalsGetValue(pending_key(), "0")) or 0
end
local function add_pending(amount)
    GlobalsSetValue(pending_key(), tostring(wallet_pending() + amount))
    credit_ready = true
end
local function valid_total(total)
    return valid_num(total) and total >= 0 and total <= max_delta and total % 1 == 0
end
local function host_total()
    return tonumber(GlobalsGetValue(epoch_key(host_total_key), "0")) or 0
end
local function account_total(total)
    if not valid_total(total) then return end
    local previous = tonumber(GlobalsGetValue(epoch_key(seen_total_key), "0")) or 0
    if total > previous then
        -- This is a monotonically increasing sum of loot income, never the
        -- host's wallet. Applying its difference also repairs grants lost
        -- while this client was loading, disconnected or not yet spawned.
        add_pending(total - previous)
        GlobalsSetValue(epoch_key(seen_total_key), tostring(total))
    end
end
local function read_var(entity, name)
    for _, c in ipairs(EntityGetComponentIncludingDisabled(entity, "VariableStorageComponent") or {}) do
        if ComponentGetValue2(c, "name") == name then return c end
    end
end
local function set_var(entity, name, field, value)
    local c = read_var(entity, name)
    if c then ComponentSetValue2(c, field, value)
    else
        local params = { name = name }
        params[field] = value
        EntityAddComponent2(entity, "VariableStorageComponent", params)
    end
end
local function alive()
    return ctx.ready and not ctx.run_ended and ctx.my_player and ctx.my_player.entity and M.initialize()
end
local pending_requests, legacy_requests, spawned, spawn_queue, local_copies = {}, {}, {}, {}, {}
local request_store
local prior_request_store = "ew_foxy_gold_unacked_v3"
local old_request_store = "ew_foxy_gold_unacked_v2"
local function save_requests()
    local t = {}
    for id, amount in pairs(pending_requests) do
        t[#t+1] = id .. "=" .. string.format("%.0f", amount) .. (legacy_requests[id] and "L" or "")
    end
    GlobalsSetValue(request_store, table.concat(t, ";"))
end
-- OnModInit runs before Noita creates its world-state entity. Never access
-- Globals while the world does not exist; initialize on OnWorldInitialized
-- or lazily when the first runtime packet/tick arrives.
local initialized_world, initialized_epoch
function M.initialize()
    local world=GameGetWorldStateEntity()
    if not world or world==0 or not EntityGetIsAlive(world) then return false end
    local seed = tonumber(StatsGetValue("world_seed"))
    if not seed or seed <= 0 then return false end
    local current_epoch = epoch()
    if initialized_world==world and initialized_epoch==current_epoch then return true end
    request_store = "ew_foxy_gold_unacked_v4_" .. current_epoch
    pending_requests,legacy_requests,spawned,spawn_queue,local_copies={},{},{},{},{}
    for id, amount, legacy in string.gmatch(GlobalsGetValue(request_store, "") or "", "([%w:_-]+)=(%d+)(L?)") do
        amount = tonumber(amount)
        if valid_id(id) and valid_delta(amount) then
            pending_requests[id] = amount
            legacy_requests[id] = legacy == "L" or nil
        end
    end
    -- Migrate v3 requests from an in-place update and keep them tied to the
    -- current seed/world number from now on.
    local prior = GlobalsGetValue(prior_request_store, "") or ""
    if prior ~= "" then
        for id, amount, legacy in string.gmatch(prior, "([%w:_-]+)=(%d+)(L?)") do
            amount = tonumber(amount)
            if valid_id(id) and valid_delta(amount) and not pending_requests[id] then
                pending_requests[id] = amount
                legacy_requests[id] = legacy == "L" or nil
            end
        end
        save_requests()
        GlobalsSetValue(prior_request_store, "")
    end
    -- Preserve old request escrow across upgrades. The host can settle a
    -- previously granted v2 pickup without paying the old income twice.
    local old = GlobalsGetValue(old_request_store, "") or ""
    if old ~= "" then
        for id, amount in string.gmatch(old, "([%w:_-]+)=(%d+)") do
            amount = tonumber(amount)
            if valid_id(id) and valid_delta(amount) and not pending_requests[id] then
                pending_requests[id] = amount
                legacy_requests[id] = true
            end
        end
        save_requests()
        GlobalsSetValue(old_request_store, "")
    end
    local old_pending = tonumber(GlobalsGetValue("ew_foxy_gold_pending_v2", "0")) or 0
    if old_pending > 0 then
        add_pending(old_pending)
        GlobalsSetValue("ew_foxy_gold_pending_v2", "0")
    end
    GlobalsSetValue("ew_foxy_gold_authority_v2", "1")
    credit_ready = wallet_pending() > 0
    initialized_world, initialized_epoch=world, current_epoch
    return true
end
local function known(peer, id)
    if not valid_peer(peer) then return 0 end
    local stored_epoch = GlobalsGetValue(claim_key(peer, id) .. "_epoch", "") or ""
    if stored_epoch ~= "" and stored_epoch ~= epoch() then return 0 end
    return tonumber(GlobalsGetValue(claim_key(peer, id), "0")) or 0
end
local function own_claim(id)
    return known(ctx.my_id, id)
end
local function old_known(id)
    return tonumber(GlobalsGetValue(old_claim_key(id), "0")) or 0
end
local function remove_local_copy(id)
    local entity = local_copies[id]
    if entity and EntityGetIsAlive(entity) then
        local c = read_var(entity, "ew_foxy_gold_id")
        if c and ComponentGetValue2(c, "value_string") == id then EntityKill(entity) end
    end
    local_copies[id] = nil
    spawn_queue[id] = nil
end

local function grant(peer, id, amount, old_settlement, counter)
    -- Only the actual picker can have this pending request or lose this
    -- physical instance. Other peers retain their separate copies.
    if peer == ctx.my_id then
        if pending_requests[id] then
            pending_requests[id] = nil
            legacy_requests[id] = nil
            save_requests()
        end
        remove_local_copy(id)
    end
    -- Counters may arrive via a snapshot before or after their grant. Both
    -- orders update each wallet by only the still-missing earned amount.
    local cumulative = not old_settlement and valid_total(counter) and counter > 0
    if cumulative then account_total(counter) end
    if known(peer, id) > 0 then return end
    GlobalsSetValue(claim_key(peer, id), tostring(amount))
    GlobalsSetValue(claim_key(peer, id) .. "_epoch", epoch())
    GlobalsSetValue(claim_key(peer, id) .. "_legacy", old_settlement and "1" or "0")
    if old_settlement then
        if old_known(id) > 0 then return end
        GlobalsSetValue(old_claim_key(id), tostring(amount))
    end
    if not cumulative then add_pending(amount) end
end
local function commit_host(peer, id, amount, old_settlement)
    local counter = 0
    GlobalsSetValue(claim_key(peer, id) .. "_counter", "0")
    if not old_settlement then
        local next_total = host_total() + amount
        if valid_total(next_total) then
            counter = next_total
            GlobalsSetValue(epoch_key(host_total_key), tostring(counter))
            GlobalsSetValue(claim_key(peer, id) .. "_counter", tostring(counter))
        end
        -- A fantastically large sum beyond exact Lua integer range still
        -- falls back to the existing one-claim grant, rather than losing it.
    end
    grant(peer, id, amount, old_settlement, counter)
    return counter
end
local function valid_claim(peer, id)
    if not valid_peer(peer) or not valid_id(id) then return false end
    -- Unsynchronized fallback tokens include the originating peer. A client
    -- cannot claim a different peer's fallback token.
    if string.sub(id, 1, 2) == "p:" then
        return string.sub(id, 1, #peer + 3) == "p:" .. peer .. ":"
    end
    return string.match(id, "^m:%d+:%d+:%d+$") ~= nil
end
local function authorize(peer, id, amount, legacy)
    if not ctx.is_host or not valid_claim(peer, id) or not valid_delta(amount) then return end
    local prior = known(peer, id)
    local old_settlement, counter = false, 0
    if prior == 0 then
        local old = legacy and old_known(id) or 0
        if old > 0 then
            prior, old_settlement = old, true
        else
            prior = amount
        end
        counter = commit_host(peer, id, prior, old_settlement)
    else
        -- Replay the exact original grant. Claims made before v4 have no
        -- counter and retain their old per-token accounting for migration.
        old_settlement = GlobalsGetValue(claim_key(peer, id) .. "_legacy", "0") == "1"
        counter = tonumber(GlobalsGetValue(claim_key(peer, id) .. "_counter", "0")) or 0
    end
    net.send(grant_key, { id, prior, peer, old_settlement, counter, epoch() }, true)
end
net.net_handling.mod[req_key] = function(peer, msg)
    if not alive() or not ctx.is_host or not peer or peer == ctx.my_id or type(msg) ~= "table" then return end
    -- Use authenticated transport peer, never a claimant ID in the payload.
    if msg[4] ~= epoch() then return end
    authorize(peer, msg[1], msg[2], msg[3] == true)
end
net.net_handling.mod[grant_key] = function(peer, msg)
    if not alive() or peer ~= ctx.host_id or type(msg) ~= "table" then return end
    local id, amount, claimant = msg[1], msg[2], msg[3]
    if msg[6] ~= epoch() or not valid_claim(claimant, id) or not valid_delta(amount) then return end
    grant(claimant, id, amount, msg[4] == true, msg[5])
end
net.net_handling.mod[snapshot_key] = function(peer, msg)
    if not alive() or peer ~= ctx.host_id or ctx.is_host or type(msg) ~= "table" or msg[2] ~= epoch() then return end
    account_total(msg[1])
end

-- A new local game can attach after the host has already collected loot.
-- The welcome is emitted after its player is ready. Send only to that peer,
-- with the same monotonic counter as periodic repair, never a wallet value.
function M.welcome(peer)
    if not ctx.is_host or peer == ctx.my_id or not valid_peer(peer) or not alive() then return end
    local total = host_total()
    if valid_total(total) and total > 0 then
        net.send_to_peer(peer, snapshot_key, { total, epoch() }, true)
    end
end

-- A pickup is persisted before its first request. While the proxy is recovering,
-- avoid filling its reliable stream with identical requests. Retry immediately
-- when recovery ends, including after a Lua module reload.
local was_recovering = false
local function send_request(id, amount)
    if ctx.proxy_opt.foxy_recovering then
        was_recovering = true
        return
    end
    local send = net.send_to_host or net.send
    send(req_key, { id, amount, legacy_requests[id] == true, epoch() }, true)
end

util.add_cross_call("ew_foxy_gold_pickup_v2", function(id, item, picker, delta)
    if not alive() or picker ~= ctx.my_player.entity or not valid_delta(delta) then return end
    if not valid_claim(ctx.my_id, id) then
        -- Unsynchronized, old-save or modded pickups still work. Do not let an
        -- ID collision between machines silently consume legitimate loot.
        local seq = (tonumber(GlobalsGetValue("ew_foxy_gold_fallback_seq_v4", "0")) or 0) + 1
        GlobalsSetValue("ew_foxy_gold_fallback_seq_v4", tostring(seq))
        id = "p:" .. tostring(ctx.my_id) .. ":v4:" .. tostring(GameGetFrameNum()) .. ":"
            .. tostring(item) .. ":" .. string.format("%.0f", seq)
    end
    local_copies[id] = nil -- vanilla already consumed this local instance
    if own_claim(id) > 0 then
        GlobalsSetValue("ew_foxy_gold_accepted_v2", "1")
        return
    end
    if ctx.is_host then
        -- Commit before acknowledgement; a network send failure must not
        -- double-pay the picker. A later retry can rebroadcast the grant.
        local counter = commit_host(ctx.my_id, id, delta, false)
        GlobalsSetValue("ew_foxy_gold_accepted_v2", "1")
        net.send(grant_key, { id, delta, ctx.my_id, false, counter, epoch() }, true)
    else
        if not pending_requests[id] then
            pending_requests[id] = delta
            save_requests()
        end
        GlobalsSetValue("ew_foxy_gold_accepted_v2", "1")
        send_request(id, pending_requests[id])
    end
end)

local allowed_file = {}
for _, name in ipairs({ "goldnugget", "goldnugget_10", "goldnugget_50", "goldnugget_200", "goldnugget_1000",
                        "goldnugget_10000", "goldnugget_200000", "goldnugget_x", "bloodmoney_10", "bloodmoney_50",
                        "bloodmoney_200", "bloodmoney_1000", "bloodmoney_10000", "bloodmoney_200000", "bloodmoney_x" }) do
    allowed_file["data/entities/items/pickup/" .. name .. ".xml"] = true
end
local function valid_spawn(v)
    return type(v) == "table" and valid_id(v[1]) and allowed_file[v[2]]
        and valid_num(v[3]) and valid_num(v[4]) and type(v[5]) == "boolean"
        and valid_delta(v[6]) and valid_num(v[7]) and v[7] >= 0
        and valid_num(v[8]) and v[8] >= 0 and v[8] <= 256 and v[9] == epoch()
end
-- The DES owner determines the denomination and the lifetime. Detonation
-- is a personal perk, never a property the sender can grant to a peer.
-- Match the collision widths of the vanilla drop recipes, including the
-- variable-value statue. The amount itself can be changed by other mods.
local widths = { ["10"]=6, ["50"]=9, ["200"]=12, ["1000"]=20,
                 ["10000"]=12, ["200000"]=12, x=12 }
local function trigger_size(file)
    if (tonumber(GlobalsGetValue("PERK_PICKED_EXPLODING_GOLD_PICKUP_COUNT", "0")) or 0) <= 0
        or not GameHasFlagRun("exploding_gold") then return 0 end
    return widths[file:match("_([%dx]+)%.xml$")] or 6
end
local spawn_radius, reuse_radius = 950, 1000

-- A saved nugget may outlive this Lua state. Search once for the whole
-- batch before creating any new entities. For a tight group, center
-- on the first drop. For spread-out drops we already know they are all
-- within spawn_radius of the player. Add reuse_radius to cover each circle.
local function index_saved(batch, x, y)
    local radius = spawn_radius + reuse_radius
    local cx, cy = batch[1][3], batch[1][4]
    local spread = 0
    for i = 2, #batch do
        local v = batch[i]
        spread = math.max(spread, (cx-v[3])^2 + (cy-v[4])^2)
        if spread >= spawn_radius^2 then break end
    end
    if spread < spawn_radius^2 then
        x, y, radius = cx, cy, reuse_radius + math.ceil(math.sqrt(spread))
    end
    local by_id = {}
    for _, e in ipairs(EntityGetInRadiusWithTag(x, y, radius, "gold_nugget") or {}) do
        if EntityGetIsAlive(e) then
            local c = read_var(e, "ew_foxy_gold_id")
            local id = c and ComponentGetValue2(c, "value_string")
            if id and spawn_queue[id] then
                local list = by_id[id] or {}
                list[#list + 1] = e
                by_id[id] = list
            end
        end
    end
    return by_id
end

local function spawn_id(v, candidates)
    local id, file, x, y, no_timer, amount, hp = unpack(v)
    if spawned[id] or own_claim(id) > 0 then return true end
    -- Earlier EntityLoad calls can run scripts. Recheck the live entity,
    -- its token and distance to this drop, not just to the player.
    if candidates then
        for _, existing in ipairs(candidates) do
            if EntityGetIsAlive(existing) then
                local ex, ey = EntityGetTransform(existing)
                local c = read_var(existing, "ew_foxy_gold_id")
                if ex and ey and (ex-x)^2 + (ey-y)^2 <= reuse_radius^2
                    and c and ComponentGetValue2(c, "value_string") == id then
                    spawned[id], local_copies[id] = true, existing
                    return true
                end
            end
        end
    end
    local e = EntityLoad(file, x, y)
    if not e or e == 0 then return false end
    spawned[id] = true
    local_copies[id] = e
    set_var(e, "ew_foxy_gold_id", "value_string", id)
    set_var(e, "gold_value", "value_int", amount)
    if hp > 0 then set_var(e, "hp_value", "value_float", hp) end
    -- A replica's visible lifetime starts when the entity is loaded, not
    -- when the packet first entered the queue. Preserve the actual XML timer
    -- (900 vanilla frames), and remove it only if the source had no timer.
    if no_timer then
        for _, c in ipairs(EntityGetComponentIncludingDisabled(e, "LifetimeComponent") or {}) do
            EntityRemoveComponent(e, c)
        end
    end
    local explode_size = trigger_size(file)
    if explode_size > 0 and not EntityGetFirstComponentIncludingDisabled(e, "CollisionTriggerComponent") then
        EntityAddComponent2(e, "CollisionTriggerComponent", {
            width = explode_size, height = explode_size, required_tag = "enemy", timer_for_destruction = 5,
        })
        EntityAddComponent2(e, "LuaComponent", {
            execute_every_n_frame = -1, script_collision_trigger_hit = "data/scripts/perks/gold_explosion_collision_trigger.lua",
        })
    end
    return true
end
net.net_handling.mod[spawn_key] = function(peer, msg)
    if not alive() or not peer or peer == ctx.my_id or not valid_spawn(msg) then return end
    local id = msg[1]
    if spawned[id] or spawn_queue[id] or own_claim(id) > 0 then return end
    spawn_queue[id] = { msg, GameGetFrameNum() + 900 }
end
util.add_cross_call("ew_foxy_gold_spawn_v2", function(entity, id, file, x, y, no_timer, amount, hp)
    if not alive() then return end
    -- Slot 8 stays present for v4 gold message framing, always zero.
    local msg = { id, file, x, y, no_timer, amount, hp, 0, epoch() }
    if not valid_spawn(msg) then return end
    spawned[id] = true -- owner's physical instance was created by vanilla
    local_copies[id] = entity
    net.send(spawn_key, msg, true)
end)

ModLuaFileAppend("data/scripts/items/gold_pickup.lua", path .. "pickup.lua")
ModLuaFileAppend("data/scripts/items/drop_money.lua", path .. "drop.lua")
function M.tick()
    if not alive() then return end
    local frame = GameGetFrameNum()
    if frame % 10 == 0 and next(spawn_queue) then
        local x, y = EntityGetTransform(ctx.my_player.entity)
        local batch = {}
        for id, entry in pairs(spawn_queue) do
            local v = entry[1]
            if spawned[id] or (not v[5] and frame > entry[2]) then
                spawn_queue[id] = nil
            elseif x and y and (x-v[3])^2 + (y-v[4])^2 <= spawn_radius^2
                and DoesWorldExistAt(v[3]-8, v[4]-8, v[3]+8, v[4]+8) then
                batch[#batch + 1] = v
            end
        end
        if #batch > 0 then
            local saved = index_saved(batch, x, y)
            for _, v in ipairs(batch) do
                local id = v[1]
                -- A grant can cancel a queued copy. Retry failed loads on
                -- the next tick with a fresh view of the world.
                if spawn_queue[id] and spawn_id(v, saved[id]) then spawn_queue[id] = nil end
            end
        end
    end
    if frame % 10 == 0 then
        for id, entity in pairs(local_copies) do
            if not EntityGetIsAlive(entity) then local_copies[id] = nil end
        end
    end
    if ctx.is_host then
        if frame % 120 == 5 then
            net.send(snapshot_key, { host_total(), epoch() }, true)
        end
    elseif ctx.proxy_opt.foxy_recovering then
        was_recovering = true
    elseif was_recovering or frame % 120 == 5 then
        was_recovering = false
        for id, amount in pairs(pending_requests) do
            send_request(id, amount)
        end
    end
end

function M.apply(wallet)
    if not M.initialize() then return end
    local pending = wallet_pending()
    if pending > 0 and wallet and wallet ~= 0 then
        local money = ComponentGetValue2(wallet, "money")
        if type(money) == "number" then
            ComponentSetValue2(wallet, "money", money + pending)
            GlobalsSetValue(pending_key(), "0")
            credit_ready = false
        end
    end
end
return M
