local net_handling = dofile_once("mods/quant.ew/files/core/net_handling.lua")

local module = {}
local heart_stock = dofile_once("mods/quant.ew/files/system/heart_statue/heart_stock.lua")
local private_hp = "ew_foxy_personal_hearts_active"

-- Normal and Alternate both have a local health pool. PvP and shared
-- health keep their own pickup handlers and unique item rules.
local function personal_hearts()
    return ctx.proxy_opt.game_mode == "local_health" and not ctx.proxy_opt.pvp
end

function module.on_world_initialized()
    if personal_hearts() then GameAddFlagRun(private_hp)
    elseif GameHasFlagRun(private_hp) then GameRemoveFlagRun(private_hp) end
end

local function request_flag(flag)
    net.send_flags("0" .. flag)
end

function module.request_flag(flag)
    local current = coroutine.running()
    net_handling.pending_requests[flag] = current
    request_flag(flag)
    return coroutine.yield()
end

-- A callback only records the answer; entity changes stay in the frame hook.
function module.request_flag_async(flag, callback)
    if net_handling.pending_requests[flag] ~= nil then return false end
    net_handling.pending_requests[flag] = callback
    request_flag(flag)
    return true
end

local function request_flag_slow(flag, ent)
    net.send_flags("1" .. ent .. " " .. flag)
end

-- Only these locations use the 64-pixel grid. Index by filename so an
-- ordinary projectile needs neither its transform nor either player tag.
local special_site = {
    ["data/entities/props/physics_fungus.xml"] = function(x, y)
        return (x == -29 or x == -28 or x == -27) and (y == -20 or y == -19)
    end,
    ["data/entities/props/physics_fungus_big.xml"] = function(x, y) return x == -29 and y == -20 end,
    ["data/entities/props/physics_fungus_small.xml"] = function(x, y) return x == -27 and y == -19 end,
    ["data/entities/items/pickup/evil_eye.xml"] = function(x, y) return x == -39 and y == -4 end,
}

local function flag_position(ent, unique, site, seed)
    if unique then
        local x, y = EntityGetTransform(ent)
        return math.floor(x / 512), math.floor(y / 512)
    end
    if site then
        local x, y = EntityGetTransform(ent)
        local lx, ly = math.floor(x / 64), math.floor(y / 64)
        if site(lx, ly) then return lx, ly end
    end
    if seed ~= nil then
        return ComponentGetValue2(seed, "pos_x"), ComponentGetValue2(seed, "pos_y")
    end
end

function module.on_new_entity(arr)
    for _, ent in ipairs(arr) do
        if
            not EntityHasTag(ent, "ew_des")
            and (not EntityHasTag(ent, "ew_foxy_personal_item")
                or (personal_hearts() and EntityHasTag(ent,"ew_foxy_personal_heart")))
            and EntityGetRootEntity(ent) == ent
        then
            local f = EntityGetFilename(ent)
            local kind = heart_stock.kind[f]
            local personal = kind and personal_hearts()
            local unique = not personal and EntityHasTag(ent, "ew_unique")
            local site = special_site[f]
            local seed
            if not personal and not unique then
                seed = EntityGetFirstComponentIncludingDisabled(ent, "PositionSeedComponent")
                if seed == nil and not site then goto continue end
            end
            if EntityHasTag(ent, "polymorphed_player") or EntityHasTag(ent, "ew_peer") then goto continue end
            if personal then
                -- HP must not pass through EW's unique-entity deletion.
                local x, y = EntityGetTransform(ent)
                ewext.notrack(ent)
                local sx,sy=heart_stock.adopt(ent,x,y,kind)
                if sx then
                    local rules=dofile_once("mods/quant.ew/files/system/heart_statue/revive_rules.lua")
                    rules.discover(sx,sy,kind)
                end
            else
                local x, y = flag_position(ent, unique, site, seed)
                if x ~= nil then
                    local flag = f .. ":" .. x .. ":" .. y
                    ewext.notrack(ent)
                    request_flag_slow(flag, ent)
                end
            end
        end
        ::continue::
    end
end

local function request_moon_flag_slow(x, y, dark)
    local flag = "ew_moon_spawn" .. ":" .. math.floor(x / 512) .. ":" .. math.floor(y / 512)
    local b = "0"
    if dark then
        b = "1"
    end
    net.send_flags("2" .. math.floor(x) .. " " .. math.floor(y) .. " " .. b .. " " .. flag)
end

util.add_cross_call("ew_moon_spawn", function(x, y, dark)
    request_moon_flag_slow(x, y, dark)
end)

return module
