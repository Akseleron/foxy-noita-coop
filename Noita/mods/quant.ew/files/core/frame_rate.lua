-- GameGetFrameNum resets when the host starts a new world. The real-time
-- clock also includes menus and can span several runs in the same process.
local M = {}

function M.valid(value)
    return type(value) == "number" and value >= 1 and value <= 60 and value % 1 == 0
end

function M.ratio(from, to)
    if M.valid(from) and M.valid(to) then return from / to end
    return 1
end

function M.new()
    local frame, time, sent, previous
    return function(now_frame, now)
        if type(now) ~= "number" or not (now >= 0 and now < math.huge) then return end
        local first, start = frame, time
        frame, time = now_frame, now
        if not first or now_frame <= first or now <= start then
            sent, previous = nil, nil
            return
        end
        local rate = math.min(60, math.max(1, math.floor((now_frame - first) / (now - start) + 0.5)))
        -- Refresh an unchanged rate occasionally. Otherwise a single lost
        -- datagram, or a late arrival, can leave the peer at launch speed.
        if previous == rate and now_frame - sent < 120 then return end
        sent, previous = now_frame, rate
        return rate
    end
end

return M
