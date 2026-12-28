-- Keep overrides lexical to this invocation. The vanilla bullet helper
-- needs the projectile ID to annotate some outcomes. Installing a global
-- hook on each status tick would also retain all earlier die closures.
local status = [[
local ew_die = dofile_once("mods/quant.ew/files/system/dice/effects.lua")
local ew_roll = ew_die.begin(entity_id, pos_x, pos_y)
if not ew_roll then return end
local ew_shoot, ew_add, ew_kill = shoot_projectile, EntityAddComponent, EntityKill
local function shoot_projectile(...)
    if not ew_roll.owner then return end
    local projectile = ew_shoot(...)
    ew_die.projectile(ew_roll, projectile)
    return projectile
end
local function EntityAddComponent(target, ...)
    if ew_roll.owner and target and target ~= 0 then return ew_add(target, ...) end
end
local function EntityKill(target)
    if ew_roll.owner then return ew_kill(target) end
end
]]
for _, file in ipairs({ "data/scripts/items/greed_die_status.lua", "data/scripts/items/die_status.lua" }) do
    local src = ModTextFileGetContent(file)
    local pattern = "SetRandomSeed%s*%(%s*GameGetFrameNum%s*%(%s*%)%s*,%s*pos_x%s*%+%s*pos_y%s*%+%s*entity_id%s*%)"
    local patched, count = src:gsub(pattern, function() return status end, 1)
    if count == 1 then
        ModTextFileSetContent(file, patched .. "\new_die.finish(ew_roll)\n")
    elseif not src:find("ew_die.begin", 1, true) then
        print("FoxyEW: missing die status hook in " .. file)
    end
end

local s = "GetUpdatedEntityID()\n"
    .. 'local util = dofile_once("mods/quant.ew/files/resource/util_min.lua")\n'
    .. "if not util.do_i_own(entity_id) then\n"
    .. "return\n"
    .. "end"
local lst = {
    "data/scripts/items/broken_wand_spells.lua",
    "data/scripts/buildings/sun/spot_2.lua",
    "data/scripts/items/broken_wand_throw.lua",
}
for _, f in ipairs(lst) do
    util.prepend(f, "GetUpdatedEntityID()", s)
end
-- The native kick callback still fires on remote copies. Only the peer
-- simulating the die may start the roll and spawn its gameplay effects.
local roll_file = "data/scripts/items/die_roll.lua"
local wire = dofile_once("mods/quant.ew/files/core/wire_fields.lua")
local rpc = net.new_rpc_namespace_with_id("foxy_ew_dice_kick_", true)
local dice = {
    ["data/entities/items/pickup/physics_die.xml"] = true,
    ["data/entities/items/pickup/physics_greed_die.xml"] = true,
}

local function find_storage(entity, name)
    for _, storage in ipairs(EntityGetComponentIncludingDisabled(entity, "VariableStorageComponent") or {}) do
        if ComponentGetValue2(storage, "name") == name then
            return storage
        end
    end
end

local function can_kick(entity, player)
    if not entity or not player or not EntityGetIsAlive(entity) or not EntityGetIsAlive(player) then
        return false
    end
    if not dice[EntityGetFilename(entity)] or EntityGetRootEntity(entity) ~= entity then
        return false
    end
    local x, y = EntityGetTransform(entity)
    local px, py = EntityGetTransform(player)
    return x ~= nil and px ~= nil and (x-px)^2 + (y-py)^2 <= 144^2
end

-- Keep a single input edge per peer. One press can contact several
-- different dice, and physics may invoke the same callback every frame.
local previous, sent = {}, {}
local function first_contact(history, peer, frame, gid)
    local press = history[peer]
    if not press or press.frame ~= frame then
        press = {frame=frame}
        history[peer] = press
    end
    if press[gid] then return false end
    press[gid] = true
    return true
end

local function valid_seed(seed)
    return wire.number(seed) and seed % 1 == 0 and seed >= -2147483648 and seed <= 2147483647
end
rpc.opts_reliable()
function rpc.kick(gid, frame, seed)
    if not wire.gid(gid) or not wire.number(frame) or frame <= 0 or frame > 2147483647
        or frame % 1 ~= 0 or not valid_seed(seed) then return end
    local sender = ctx.rpc_player_data
    local entity = ewext.find_by_gid(gid)
    if not sender or not can_kick(entity, sender.entity) or not util.do_i_own(entity) then
        return
    end
    local tracked = find_storage(entity, "ew_gid_lid")
    if not tracked or ComponentGetValue2(tracked, "value_string") ~= gid then return end
    -- Native remote physics may beat the reliable callback. Only the
    -- exact idle generation the kicker saw is eligible to start here.
    local rng = find_storage(entity, "ew_rng")
    local last = find_storage(entity, "ew_foxy_last_roll")
    if not rng or ComponentGetValue2(rng, "value_int") ~= seed
        or (last and ComponentGetValue2(last, "value_int") == seed)
        or not first_contact(previous, ctx.rpc_peer_id, frame, gid) then return end
    local storage = find_storage(entity, "rolling")
    if storage and ComponentGetValue2(storage, "value_int") == 0 then
        ComponentSetValue2(storage, "value_int", 1)
        local x, y = EntityGetTransform(entity)
        if #EntityGetInRadiusWithTag(x, y, 480, "player_unit") > 0 then
            GamePrint("$item_die_roll")
        end
        for _, sprite in ipairs(EntityGetComponent(entity, "SpriteComponent") or {}) do
            ComponentSetValue2(sprite, "rect_animation", "roll")
        end
    end
end

util.add_cross_call("ew_foxy_dice_kick", function(entity, kicker)
    if not ctx.ready or ctx.run_ended or ctx.recovery_guard_active or ctx.proxy_opt.foxy_recovering
        or (ctx.recovery_actions and ctx.recovery_actions.Kick)
        or not ctx.my_player or kicker ~= ctx.my_player.entity or not can_kick(entity, kicker)
        or util.do_i_own(entity) then return end
    local controls = EntityGetFirstComponentIncludingDisabled(kicker, "ControlsComponent")
    if not controls or not ComponentGetValue2(controls, "enabled") then return end
    local press = ComponentGetValue2(controls, "mButtonFrameKick")
    local now = GameGetFrameNum()
    if not press or press <= 0 or press > now or now - press > 60 then return end
    local tracked = find_storage(entity, "ew_gid_lid")
    local gid = tracked and ComponentGetValue2(tracked, "value_string")
    local rng = find_storage(entity, "ew_rng")
    local seed = rng and ComponentGetValue2(rng, "value_int")
    if wire.gid(gid) and valid_seed(seed) and first_contact(sent, ctx.my_id, press, gid) then
        rpc.kick(gid, press, seed)
    end
end)

-- Use the same physical-copy token as monster drops. The DES roll
-- seed is a signed i32, so shift it to a decimal token without losing bits.
local function token(gid, seed, index)
    return "m:" .. gid .. ":" .. string.format("%.0f", seed + 2147483648) .. ":" .. index
end

-- With shared income disabled the wallet module has no network handlers.
-- Only this narrowly typed, one-shot recipe is needed for a private copy.
local denominations = { [10]=true, [50]=true, [200]=true }
local function gold_file(amount)
    return "data/entities/items/pickup/goldnugget_" .. amount .. ".xml"
end
rpc.opts_reliable()
function rpc.private_gold(gid, seed, index, amount, x, y)
    if not ctx.ready or ctx.run_ended or ctx.proxy_opt.share_gold or not wire.gid(gid)
        or not valid_seed(seed)
        or not wire.number(index) or index % 1 ~= 0 or index < 1 or index > 64
        or not denominations[amount] or not wire.position(x, y) then return end
    local die = ewext.find_by_gid(gid)
    if not die or not EntityGetIsAlive(die) or util.do_i_own(die)
        or EntityGetFilename(die) ~= "data/entities/items/pickup/physics_greed_die.xml" then return end
    local tracked = find_storage(die, "ew_gid_lid")
    if not tracked or ComponentGetValue2(tracked, "value_string") ~= gid then return end
    local dx, dy = EntityGetTransform(die)
    if not dx or (dx-x)^2 + (dy-y)^2 > 144^2 then return end
    local key = "ew_foxy_die_copy_" .. token(gid, seed, index)
    if GameHasFlagRun(key) then return end
    local copy = EntityLoad(gold_file(amount), x, y)
    if copy and copy ~= 0 then GameAddFlagRun(key) end
end

util.add_cross_call("ew_foxy_die_gold", function(item, gid, seed, index)
    if not wire.gid(gid) or not EntityGetIsAlive(item) then return end
    local file = EntityGetFilename(item)
    local amount = tonumber(file:match("^data/entities/items/pickup/goldnugget_(%d+)%.xml$"))
    if not denominations[amount] then return end
    local x, y = EntityGetTransform(item)
    local id = token(gid, seed, index)
    if not ctx.proxy_opt.share_gold then
        GameAddFlagRun("ew_foxy_die_copy_" .. id)
        rpc.private_gold(gid, seed, index, amount, x, y)
        return
    end
    EntityAddComponent2(item, "VariableStorageComponent", { name="ew_foxy_gold_id", value_string=id })
    local value = find_storage(item, "gold_value")
    local lifetime = EntityGetFirstComponentIncludingDisabled(item, "LifetimeComponent")
    local no_timer = not lifetime or lifetime == 0 or ComponentGetValue2(lifetime, "lifetime") == -1
    CrossCall("ew_foxy_gold_spawn_v2", item, id, file, x, y, no_timer,
        value and ComponentGetValue2(value, "value_int") or amount, 0)
end)

util.prepend(roll_file, "function roll()", [[
local ew_dice_util = dofile_once("mods/quant.ew/files/resource/util_min.lua")
function roll()
    if not ew_dice_util.do_i_own(GetUpdatedEntityID()) then
        return
    end
]])
util.prepend(roll_file, "function kick()", [[function kick(entity_who_kicked)
    -- Resting contact can call kick() without a player kick. The game
    -- applies a real kick later in the animation, after the key went up.
    -- Do not suppress non-player interactions or the damage callback.
    if entity_who_kicked and entity_who_kicked ~= 0 and EntityGetIsAlive(entity_who_kicked)
        and (EntityHasTag(entity_who_kicked, "player_unit") or EntityHasTag(entity_who_kicked, "ew_client")) then
        local c = EntityGetFirstComponentIncludingDisabled(entity_who_kicked, "ControlsComponent")
        local at = c and ComponentGetValue2(c, "mButtonFrameKick")
        local frame = GameGetFrameNum()
        if not at or at <= 0 or at > frame or frame-at > 60 then return end
        if not EntityHasTag(entity_who_kicked, "ew_client") then
            local kicker = EntityGetFirstComponentIncludingDisabled(entity_who_kicked, "KickComponent")
            if not ComponentGetValue2(c, "enabled") or (kicker and not ComponentGetIsEnabled(kicker)) then return end
        end
    end
    if not ew_dice_util.do_i_own(GetUpdatedEntityID()) then
        CrossCall("ew_foxy_dice_kick", GetUpdatedEntityID(), entity_who_kicked)
        return
    end]])
return {}
