-- Host-authoritative, optional feature. No proxy protocol or executable changes.
local M = {}
local ready_flag = "ew_foxy_personal_shops_ready"
local enabled_flag = "ew_foxy_personal_shops"
local mode_key = "foxy.ew.personal_shop.mode.v1"
local request_key = "foxy.ew.personal_shop.request.v1"
local chosen
local next_request = 0

local function announce(enabled)
    print("EW personal shops and world wands (host): " .. tostring(enabled))
    if ctx.proxy_opt.pvp then return end
    GamePrint(GameTextGetTranslatedOrNot(enabled and "$ew_foxy_personal_shops_on" or "$ew_foxy_personal_shops_off"))
end

local function apply(enabled)
    if enabled then
        GameAddFlagRun(enabled_flag)
    else
        GameRemoveFlagRun(enabled_flag)
    end
    GameAddFlagRun(ready_flag)
end

function M.on_world_initialized()
    GameRemoveFlagRun(ready_flag)
    GameRemoveFlagRun(enabled_flag)
    chosen = nil
    next_request = 0
    if ctx.is_host then
        -- A missing setting gets the new default; never reinterpret a saved false.
        chosen = not ctx.proxy_opt.pvp and ModSettingGet("quant.ew.personal_shops") ~= false
        apply(chosen)
    end
end

net.net_handling.mod[request_key] = function(peer, request)
    if not ctx.is_host or not ctx.ready or ctx.run_ended or chosen == nil
        or type(peer) ~= "string" or peer == ctx.my_id or request ~= true then
        return
    end
    net.send(mode_key, { peer, chosen }, true)
end

net.net_handling.mod[mode_key] = function(peer, data)
    if ctx.is_host or not ctx.ready or ctx.run_ended or chosen ~= nil or peer ~= ctx.host_id
        or type(data) ~= "table" or data[1] ~= ctx.my_id or type(data[2]) ~= "boolean" then
        return
    end
    chosen = not ctx.proxy_opt.pvp and data[2]
    announce(chosen)
    apply(chosen)
end

function M.on_world_update_host()
    if ctx.ready and not ctx.run_ended and chosen ~= nil and next_request == 0 then
        next_request = math.huge
        announce(chosen)
    end
end

function M.on_world_update_client()
    if not ctx.ready or ctx.run_ended or chosen ~= nil then
        return
    end
    local now = GameGetFrameNum()
    if now >= next_request then
        next_request = now + 180
        net.send(request_key, true, true)
    end
end

return M
