-- Only for periodic absolute state. Never intercept gameplay events. Retain the
-- first repeat after a change because these snapshots are sent best-effort.
local M={}
function M.new(period)
    local previous,last_time,entity,repeat_once
    local function reset()
        previous,last_time,entity,repeat_once=nil,nil,nil,nil
    end
    local function due(frame,owner,unchanged)
        local pressure=tonumber(ctx.proxy_opt and ctx.proxy_opt.foxy_net_pressure) or 0
        local changed=not unchanged or not previous or owner~=entity or frame<previous
        local now=GameGetRealWorldTimeSinceStarted and GameGetRealWorldTimeSinceStarted()
        if not changed and not repeat_once and pressure>=1 then
            local interval=period*(pressure>=2 and 5 or 2)
            -- Low local FPS must not make refresh arbitrarily slow.
            if frame-previous<interval and (not now or not last_time
                or (now>=last_time and now-last_time<1.2)) then
                return false
            end
        end
        previous,last_time,entity,repeat_once=frame,now,owner,changed
        return true
    end
    return due,reset
end

function M.empty(period)
    local due,reset=M.new(period)
    local was_empty=false
    local function refresh(frame,owner,empty)
        local send=due(frame,owner,empty and was_empty)
        was_empty=empty
        return send
    end
    return refresh,reset
end
return M
