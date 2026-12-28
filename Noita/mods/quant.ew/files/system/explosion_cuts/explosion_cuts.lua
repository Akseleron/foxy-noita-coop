local mod = {}

local alive = {}

local nxml = dofile_once("mods/quant.ew/files/lib/nxml.lua")

local mats = {}
local checksum
local received, warned = {}, {}
local reply_key = "foxy.ew.materials.v5"
local DIGEST = 2

local rpc = net.new_rpc_namespace()

local function send_mats()
    local content_materials = ModTextFileGetContent("data/materials.xml")
    local xml_orig = nxml.parse(content_materials)
    local names, records = {}, {}
    local i = 0
    local name = CellFactory_GetName(i)
    while name ~= "unknown" do
        mats[name] = i
        names[i+1] = #name .. ":" .. name
        i = i + 1
        name = CellFactory_GetName(i)
    end
    net.proxy_bin_send(DIGEST, table.concat(names))
    local info = {}
    for element in xml_orig:each_child() do
        if element.name == "CellDataChild" or element.name == "CellData" then
            local hp = element.attr.hp or 100
            local dur = element.attr.durability or 0
            local cell_type = element.attr.cell_type or "liquid"
            local liquid_sand = element.attr.liquid_sand or 0
            local liquid_static = element.attr.liquid_static or 0
            if element.attr._parent ~= nil then
                local p = info[element.attr._parent]
                if p ~= nil then
                    dur = element.attr.durability or p[1]
                    hp = element.attr.hp or p[2]
                    cell_type = element.attr.cell_type or p[3]
                    liquid_sand = element.attr.liquid_sand or p[4]
                    liquid_static = element.attr.liquid_static or p[5]
                end
            end
            info[element.attr.name] = { dur, hp, cell_type, liquid_sand, liquid_static }
            local id = mats[element.attr.name]
            if id ~= nil then
                records[#records+1] = table.concat({
                    id, dur, hp, cell_type, tostring(liquid_sand), tostring(liquid_static), tostring(element.attr.wang_color),
                }, " ")
            end
        end
    end
    net.proxy_send("material_list", table.concat(records, " "))
end

local first = true

local function track(ent)
    local data = {}
    alive[ent] = data
    return data
end

-- The spell operates in a different Lua state. Its one-frame lifetime can
-- retire the donor before the next component scan. Clear only its explosion,
-- preserving any independent terrain conversion attached to the same body.
local function forget_explosion(ent)
    local data = alive[ent]
    if data then data.expl = nil end
end

util.add_cross_call("ew_foxy_consume_projectile", function(ent, component)
    if not ent or ent == 0 or not component or not EntityGetIsAlive(ent)
        or EntityGetFirstComponent(ent, "ProjectileComponent") ~= component
        or ComponentGetValue2(component, "on_death_explode")
        or ComponentGetValue2(component, "on_lifetime_out_explode") then return end
    forget_explosion(ent)
    if EntityHasTag(ent, "ew_projectile_position_sync") then
        ewext.des_consume_projectile(ent)
    end
end)

-- ewext has already matched the owner, lid and gid of this terminal record.
-- This callback is local only. Never retire an item or a different body.
function EwextFoxyConsumeProjectile(ent)
    if not EntityHasTag(ent, "ew_projectile_position_sync") then return false end
    local comp = EntityGetFirstComponentIncludingDisabled(ent, "ProjectileComponent")
    if not comp then return false end
    ComponentSetValue2(comp, "on_death_explode", false)
    ComponentSetValue2(comp, "on_lifetime_out_explode", false)
    ComponentSetValue2(comp, "collide_with_entities", false)
    ComponentSetValue2(comp, "collide_with_world", false)
    forget_explosion(ent)
    return true
end

local function hole(ent, data, x, y)
    local ce = EntityGetFirstComponent(ent, "CellEaterComponent")
    if
        ce == nil
        or ComponentGetValue2(ce, "only_stain")
        or ComponentGetValue2(ce, "limited_materials")
        or EntityGetFirstComponent(ent, "PhysicsBodyComponent") ~= nil
    then
        return
    end
    data = data or track(ent)
    if x == nil then x, y = EntityGetTransform(ent) end
    local lx, ly = data.hole_x, data.hole_y
    -- A subpixel step can still carve a circle in the proxy. Compare before flooring.
    if lx == x and ly == y then return end
    local n = ComponentGetValue2(ce, "radius")
    local probability = math.floor(ComponentGetValue2(ce, "eat_probability"))
    if lx == nil then
        local inp = math.floor(x) .. " " .. math.floor(y) .. " " .. math.floor(n) .. " 0 " .. probability
        net.proxy_send("cut_through_world_circle", inp)
    else
        local inp = math.floor(x) .. " " .. math.floor(lx) .. " " .. math.floor(y) .. " " .. math.floor(ly)
            .. " " .. n .. " " .. probability
        net.proxy_send("cut_through_world_line", inp)
    end
    data.hole_x, data.hole_y = x, y
end

local function update(ent)
    -- Modifiers may change components in flight. Reuse snapshot storage, but
    -- read the live fields each tick and share coordinates only within this call.
    local data = alive[ent]
    local x, y
    local proj = EntityGetFirstComponentIncludingDisabled(ent, "ProjectileComponent")
    if
        proj ~= nil
        and (ComponentGetValue2(proj, "on_death_explode") or ComponentGetValue2(proj, "on_lifetime_out_explode"))
    then
        local get = ComponentObjectGetValue2
        local r = get(proj, "config_explosion", "explosion_radius")
        if r > 4 then
            x, y = EntityGetTransform(ent)
            -- Read everything before changing the last complete snapshot. A
            -- disappearing component may throw partway through these calls.
            local durability = get(proj, "config_explosion", "max_durability_to_destroy")
            local energy = get(proj, "config_explosion", "ray_energy")
            local enabled = get(proj, "config_explosion", "hole_enabled")
            local liquid = get(proj, "config_explosion", "hole_destroy_liquid")
            local probability = get(proj, "config_explosion", "create_cell_probability")
            -- Both proxy paths put air into the cut when the transmitted
            -- (floored) chance is zero. Read the current material again on
            -- the very first tick a modifier enables it, including mid-flight.
            local material
            if not (probability >= 0 and probability < 1) then
                material = get(proj, "config_explosion", "create_cell_material")
            end
            data = data or track(ent)
            local expl = data.expl
            if expl then
                expl[1], expl[2], expl[3] = x, y, r
                expl[4], expl[5], expl[6] = durability, energy, enabled
                expl[7], expl[8], expl[9] = liquid, material, probability
            else
                data.expl = { x, y, r, durability, energy, enabled, liquid, material, probability }
            end
        elseif data then
            data.expl = nil
        end
    elseif proj and data then
        -- Both flags were explicitly read as off on a still-live projectile.
        data.expl = nil
    end
    local mat = EntityGetFirstComponent(ent, "MagicConvertMaterialComponent")
    if mat ~= nil and ComponentGetValue2(mat, "from_material_tag") == "[solid]" then
        if x == nil then x, y = EntityGetTransform(ent) end
        local radius = ComponentGetValue2(mat, "radius")
        local material = ComponentGetValue2(mat, "to_material")
        data = data or track(ent)
        local del = data.del
        if del then
            del[1], del[2], del[3], del[4] = x, y, radius, material
        else
            data.del = { x, y, radius, material }
        end
    end
    hole(ent, data, x, y)
end

local function compare(peer, digest)
    if not peer or peer == ctx.my_id or type(digest) ~= "string" or #digest ~= 32 then return end
    if not checksum then
        received[peer] = digest
    elseif digest ~= checksum then
        if not warned[peer] then
            local player = ctx.players[peer]
            local name = player and player.name or peer
            local ru = GameTextGetTranslatedOrNot("$current_language") == "русский"
            GamePrint(ru and ("Материалы отличаются от набора игрока " .. name .. ". Проверьте порядок модов.")
                or ("Materials differ from " .. name .. ". Check mod order."))
            warned[peer] = true
        end
    else
        warned[peer] = nil
    end
end

rpc.opts_reliable()
function rpc.check_mats(digest)
    compare(ctx.rpc_peer_id, digest)
end

net.net_handling.mod[reply_key] = compare
net.net_handling.proxy[DIGEST] = function(_, digest)
    if checksum or type(digest) ~= "string" or #digest ~= 32 then return end
    checksum = digest
    rpc.check_mats(checksum)
    for peer, remote in pairs(received) do compare(peer, remote) end
    received = {}
end

function mod.on_peer_leave(peer)
    received[peer], warned[peer] = nil, nil
end

function mod.on_peer_welcome(peer)
    if checksum and peer ~= ctx.my_id then net.send_to_peer(peer, reply_key, checksum, true) end
end

local exists

local new_ents = {}

function mod.on_new_entity(arr)
    if ctx.is_host then
        for _, ent in ipairs(arr) do
            table.insert(new_ents, ent)
        end
    end
end

function mod.on_world_update()
    if first then
        send_mats()
        first = false
    end
    if not ctx.is_host then
        return
    end
    -- Everything is sent the frame it happens. This used to be capped per frame
    -- (summed explosion radii, cell eater travel) and the rest carried over, to
    -- spread the proxy's terrain work and the resulting world sync to peers.
    -- Peers now apply that terrain natively, so the spreading was just latency.
    for ent, data in pairs(alive) do
        if not EntityGetIsAlive(ent) then
            if data.expl ~= nil then
                local inp = math.floor(data.expl[1])
                    .. " "
                    .. math.floor(data.expl[2])
                    .. " "
                    .. math.floor(data.expl[3])
                    .. " "
                    .. math.floor(data.expl[4])
                    .. " "
                    .. math.floor(data.expl[5])
                    .. " "
                    .. tostring(data.expl[6])
                    .. " "
                    .. tostring(data.expl[7])
                    .. " "
                    .. (mats[data.expl[8] or "air"] or 0)
                    .. " "
                    .. math.floor(data.expl[9])
                net.proxy_send("cut_through_world_explosion", inp)
                exists = true
            end
            if data.del ~= nil then
                local inp = math.floor(data.del[1])
                    .. " "
                    .. math.floor(data.del[2])
                    .. " "
                    .. math.floor(data.del[3])
                    .. " "
                    .. math.floor(data.del[4])
                net.proxy_send("cut_through_world_circle", inp)
            end
            alive[ent] = nil
        else
            update(ent)
        end
    end
    for _, ent in ipairs(new_ents) do
        update(ent)
    end
    new_ents = {}
    if exists then
        net.proxy_send("flush_exp", "")
        exists = nil
    end
end

return mod
