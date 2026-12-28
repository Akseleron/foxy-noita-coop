local map_scope = dofile_once("mods/quant.ew/files/core/map_scope.lua")
-- Map chunks received from another EW client need not fire their original
-- Wang callback locally. A host catalogue lets explorers materialize only
-- their own copy when close and when there is solid world data at the slot.
-- The same index replays Holy Mountain shops for peers who receive the scene
-- only through world synchronization.
local M = {}
local path = "mods/quant.ew/files/system/world_wands/"
local is_world_wand = dofile_once(path .. "assets.lua")
local spawner = dofile_once(path .. "spawn.lua")
local personal = dofile_once("mods/quant.ew/files/system/shop_slots/personal.lua")
local world_shops = dofile_once("mods/quant.ew/files/system/shop_slots/world.lua")
local stock = dofile_once("mods/quant.ew/files/system/shop_slots/stock.lua")
stock.register_calls()
local origin_key = "foxy.ew.world_wand.discovered.v1"
local catalog_key = "foxy.ew.world_wand.catalog.v1"
local request_key = "foxy.ew.world_wand.nearby.v1"
if net.map_messages then net.map_messages(origin_key, catalog_key, request_key) end
local catalog, pending, last_request = {}, {}, {}
local count, queued = 0, 0
local stored_prefix = "ew_foxy_catalog_v2_"
local restored = false
local max_catalog, max_pending = 4096, 512
local function enabled()
    return ctx.ready and not ctx.run_ended and not ctx.proxy_opt.pvp
        and GameHasFlagRun("ew_foxy_personal_shops")
end

local function coordinate(n)
    return type(n) == "number" and n == n and math.abs(n) <= 1000000
end

local function valid(v)
    if type(v) ~= "table" or type(v[1]) ~= "string" or #v[1] > 100
        or not coordinate(v[3]) or not coordinate(v[4]) then
        return false
    end
    if v[2] == "temple_shop" then
        return v[1] == personal.temple_key(v[3], v[4]) and BiomeMapGetName(v[3], v[4]) == "$biome_holymountain"
    end
    if v[2] == "world_shop" then
        return world_shops.matches(v[5], v[6]) and v[1] == world_shops.callback_key(v[5], v[6], v[3], v[4])
    end
    if not is_world_wand(v[2]) then return false end
    local pattern = "^ew_foxy_world_wand_spot_" .. map_scope.tag() .. "(-?%d+%.%d+)_(-?%d+%.%d+)_(%d+)$"
    local sx, sy, slot = v[1]:match(pattern)
    sx, sy, slot = tonumber(sx), tonumber(sy), tonumber(slot)
    return coordinate(sx) and coordinate(sy) and type(slot) == "number" and slot >= 1 and slot <= 32
        and math.abs(sx - v[3]) <= 64 and math.abs(sy - v[4]) <= 64
end

local function queue(v)
    local key = v[1]
    if queued < max_pending and pending[key] == nil and not GameHasFlagRun(key) and not stock.was_claimed("wand:"..key) then
        pending[key] = v
        queued = queued + 1
    end
end

local function encode(v)
    return table.concat({v[1],v[2],tostring(v[3]),tostring(v[4]),v[5] or "",v[6] or ""},"|")
end
local function decode(raw)
    if type(raw)~="string" or #raw>512 then return end
    local key,kind,x,y,file,callback=raw:match("^([^|]+)|([^|]+)|([^|]+)|([^|]+)|([^|]*)|([^|]*)$")
    if not key then return end
    return {key,kind,tonumber(x),tonumber(y),file~="" and file or nil,callback~="" and callback or nil}
end
local function restore()
    if restored or not ctx.is_host then return end
    restored=true
    if type(GlobalsGetValue)~="function" then return end
    local size=math.min(max_catalog,math.max(0,math.floor(tonumber(GlobalsGetValue(stored_prefix.."count","0")) or 0)))
    for i=1,size do
        local v=decode(GlobalsGetValue(stored_prefix..i,""))
        if valid(v) and not catalog[v[1]] then
            catalog[v[1]]=v;count=count+1
        end
    end
    -- Do not overwrite the saved prefix if some records are invalid; append
    -- after its stored count so a crash/reload cannot overwrite good entries.
end
local function persist(v)
    if type(GlobalsGetValue)~="function" or type(GlobalsSetValue)~="function" then return end
    local size=math.min(max_catalog,math.max(0,math.floor(tonumber(GlobalsGetValue(stored_prefix.."count","0")) or 0)))
    if size>=max_catalog then return end
    GlobalsSetValue(stored_prefix..(size+1),encode(v))
    GlobalsSetValue(stored_prefix.."count",tostring(size+1))
end
local function register(v)
    restore()
    if catalog[v[1]] == nil and count < max_catalog then
        catalog[v[1]] = v
        count = count + 1
        persist(v)
        queue(v)
        net.send(catalog_key, { false, v }, true)
    end
end

util.add_cross_call("ew_foxy_world_wand_discovered", function(key, filename, x, y, biome, callback)
    local v = { key, filename, x, y, biome, callback }
    if enabled() and valid(v) then
        if ctx.is_host then register(v) else (net.send_to_host or net.send)(origin_key, v, true) end
    end
end)

net.net_handling.mod[origin_key] = function(peer, v)
    if not ctx.is_host or not enabled() or not valid(v) then return end
    local data = ctx.players[peer]
    if not data or data.dc or not data.entity or not EntityGetIsAlive(data.entity) then return end
    local px, py = EntityGetTransform(data.entity)
    if coordinate(px) and coordinate(py) and math.abs(px - v[3]) <= 1800 and math.abs(py - v[4]) <= 1400 then
        register(v)
    end
end

net.net_handling.mod[catalog_key] = function(peer, packet)
    if ctx.is_host or peer ~= ctx.host_id or type(packet) ~= "table"
        or (packet[1] ~= false and packet[1] ~= ctx.my_id) then
        return
    end
    for i = 2, math.min(#packet, 65) do
        if valid(packet[i]) then queue(packet[i]) end
    end
end

net.net_handling.mod[request_key] = function(peer, request)
    if not ctx.is_host or not enabled() or type(request) ~= "table"
        or not coordinate(request[1]) or not coordinate(request[2]) then return end
    local frame = GameGetFrameNum()
    if last_request[peer] and frame - last_request[peer] < 120 then return end
    last_request[peer] = frame
    restore()
    local function reply(packet)
        if net.send_to_peer then return net.send_to_peer(peer,catalog_key,packet,true) end
        net.send(catalog_key,packet,true)
    end
    local packet = { peer }
    for _, v in pairs(catalog) do
        if math.abs(request[1] - v[3]) <= 1100 and math.abs(request[2] - v[4]) <= 800 then
            packet[#packet + 1] = v
            -- All nearby records are sent, not just the same first 64 on
            -- every request. This is crucial in a dense multi-lane shop.
            if #packet >= 65 then
                reply(packet)
                packet={peer}
            end
        end
    end
    if #packet > 1 then reply(packet) end
end

function M.on_world_initialized()
    stored_prefix = "ew_foxy_catalog_v2_" .. map_scope.tag()
    stock.reset()
    catalog, pending, last_request = {}, {}, {}
    count, queued = 0, 0
    restored=false
end

M.on_biome_ready = M.on_world_initialized

function M.on_world_update()
    stock.update()
    if not enabled() then return end
    restore()
    local frame = GameGetFrameNum()
    if frame % 15 ~= 5 then return end
    local cx, cy = GameGetCameraPos()
    if not coordinate(cx) or not coordinate(cy) then return end
    if frame % 240 == 5 then
        if not ctx.is_host then
            if not ctx.proxy_opt.foxy_recovering then (net.send_to_host or net.send)(request_key, { cx, cy }, true) end
        else
            for _, v in pairs(catalog) do
                if math.abs(cx - v[3]) <= 1100 and math.abs(cy - v[4]) <= 800 then queue(v) end
            end
        end
    end
    for key, v in pairs(pending) do
        local x, y = v[3], v[4]
        if GameHasFlagRun(key) or stock.was_claimed("wand:"..key) or math.abs(cx - x) > 1400 or math.abs(cy - y) > 1100 then
            pending[key] = nil
            queued = queued - 1
        elseif math.abs(cx - x) <= 700 and math.abs(cy - y) <= 520
            and DoesWorldExistAt(x - 8, y - 8, x + 8, y + 8) then
            if v[2] == "temple_shop" then
                pending[key] = nil
                queued = queued - 1
                CrossCall("ew_foxy_replay_temple_shop", x, y)
            elseif v[2] == "world_shop" then
                pending[key] = nil
                queued = queued - 1
                CrossCall("ew_foxy_replay_world_shop", v[5], v[6], x, y)
            else
                local entity = EntityLoad(v[2], x, y)
                if entity ~= nil and entity ~= 0 then
                    if spawner.mark(entity,"wand:"..key) then
                        GameAddFlagRun(key)
                    end
                    pending[key] = nil
                    queued = queued - 1
                end
            end
        end
    end
end

return M
