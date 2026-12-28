-- Synchronize use of the one-shot vanilla Kammi (safe_haven.xml).
local module = {}
local spawn = "data/scripts/items/safe_haven_spawn.lua"
local item_xml = "data/entities/items/pickup/safe_haven.xml"
local claim_key = "foxy.kammi.claim.v1"
local grant_key = "foxy.kammi.grant.v1"
local reject_key = "foxy.kammi.reject.v1"
local prefix = "ew_foxy_kammi_"
local claims = {}
local removals = {}

local function valid_gid(gid)
    return type(gid) == "string" and #gid <= 20 and gid:match("^%d+$") ~= nil
end

local function award(gid, peer)
    local owner_key = prefix .. "owner_" .. gid
    local owner = GlobalsGetValue(owner_key, "")
    if owner == "" then
        GlobalsSetValue(owner_key, peer)
        owner = peer
    end
    claims[gid] = nil
    if owner ~= ctx.my_id then
        removals[gid] = GameGetFrameNum() + 240
    end
    return owner
end

local function host_claim(peer, gid)
    if not ctx.is_host or not ctx.ready or ctx.run_ended or not valid_gid(gid) then
        return
    end
    if GlobalsGetValue(prefix .. "owner_" .. gid, "") == "" then
        -- Issue this permission exactly once. Steam EW delivers the reliable
        -- grant in order. A restarted client cannot reclaim a spent stone.
        award(gid, peer)
        net.send(grant_key, { gid, peer }, true)
    elseif peer ~= ctx.my_id then
        net.send(reject_key, { gid, peer }, true)
    end
end

local function identity(ent)
    for _, v in ipairs(EntityGetComponentIncludingDisabled(ent, "VariableStorageComponent") or {}) do
        if ComponentGetValue2(v, "name") == "ew_gid_lid" then
            return ComponentGetValue2(v, "value_string"), ComponentGetValue2(v, "value_bool")
        end
    end
end

local function consume(ent)
    local item = EntityGetFirstComponentIncludingDisabled(ent, "ItemComponent")
    if item ~= nil then
        ComponentSetValue2(item, "is_pickable", false)
    end
    EntityKill(ent)
end

local original = ModTextFileGetContent(spawn)
if not original then
    return module
end
local marker = "elseif t == throw_time + time_spawn then"
local first, last = original:find(marker, 1, true)
if first == nil or original:find(marker, last + 1, true) ~= nil then
    -- Do not alter a different script installed by a third-party overhaul.
    return module
end

net.net_handling.mod[claim_key] = host_claim
net.net_handling.mod[grant_key] = function(peer, data)
    if peer ~= ctx.host_id or type(data) ~= "table" or not valid_gid(data[1])
        or type(data[2]) ~= "string" or data[2] == "" or #data[2] > 32
    then
        return
    end
    award(data[1], data[2])
end
net.net_handling.mod[reject_key] = function(peer, data)
    if peer ~= ctx.host_id or type(data) ~= "table" or not valid_gid(data[1]) or data[2] ~= ctx.my_id then
        return
    end
    -- Never erase a legitimate grant delivered just before its retry.
    if GlobalsGetValue(prefix .. "owner_" .. data[1], "") == "" then
        award(data[1], "consumed")
    end
end

util.add_cross_call("ew_foxy_kammi_state", function(ent, request)
    if not ctx.ready or ctx.run_ended or not EntityGetIsAlive(ent) then
        return false
    end
    local gid, owner = identity(ent)
    if not valid_gid(gid) then
        return false -- wait for normal EW tracking of the dropped item
    end

    local winner = GlobalsGetValue(prefix .. "owner_" .. gid, "")
    local used_key = prefix .. "used_" .. gid
    if (winner ~= "" and winner ~= ctx.my_id) or GlobalsGetValue(used_key, "") ~= "" then
        consume(ent)
        return false
    end
    if not request then
        return owner or winner == ctx.my_id
    end
    if winner == "" and owner then
        local frame = GameGetFrameNum()
        if not claims[gid] or claims[gid] <= frame then
            claims[gid] = frame + 30
            if ctx.is_host then
                host_claim(ctx.my_id, gid)
            else
                net.send(claim_key, gid, true)
            end
        end
        winner = GlobalsGetValue(prefix .. "owner_" .. gid, "")
    end
    if winner ~= ctx.my_id then
        return false
    end

    -- Establish the irreversible one-shot marker before effects or entities spawn.
    GlobalsSetValue(used_key, "1")
    local item = EntityGetFirstComponentIncludingDisabled(ent, "ItemComponent")
    if item ~= nil then
        ComponentSetValue2(item, "is_pickable", false)
    end
    return true
end)

function module.on_world_update()
    local frame = GameGetFrameNum()
    if frame % 12 ~= 0 then
        return
    end
    for gid, until_frame in pairs(removals) do
        local ent = ewext.find_by_gid(gid)
        if ent ~= nil and EntityGetIsAlive(ent) and EntityGetFilename(ent) == item_xml then
            consume(ent)
        end
        if frame >= until_frame then
            removals[gid] = nil
        end
    end
end

local guard = 'if not CrossCall("ew_foxy_kammi_state", GetUpdatedEntityID(), false) then return end\n'
local replacement = 'elseif t >= throw_time + time_spawn then\n'
    .. '    if not CrossCall("ew_foxy_kammi_state", entity_id, true) then return end\n'
ModTextFileSetContent(spawn, guard .. original:sub(1, first - 1) .. replacement .. original:sub(last + 1))

return module
