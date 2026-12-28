-- A granted finite charge can have an unknown outcome across a disconnect.
-- Host state lives in run Globals. A wall clock, frame number or disappearance
-- of the player can never prove that a restore did not already take place.
local M = {}
local prefix = "ew_foxy_charge5_"
local modulus = 2147483648

-- Never cancel an uncertain receipt to reuse its coordinates on the next
-- map. Keep that transaction and any matching lock in the old namespace.
function M.enter_map(tag)
    prefix = "ew_foxy_charge5_" .. tag
end

local function record(key)
    local raw = GlobalsGetValue(prefix .. key, "")
    if raw == "" then return nil end
    local nonce, anchor, phase = raw:match("^(%d+):([%d_%-]+):(%a+)$")
    if not nonce then return { phase = "unknown" } end
    return { nonce = tonumber(nonce), k = anchor, phase = phase }
end

local function write(key, anchor, nonce, phase)
    GlobalsSetValue(prefix .. key, string.format("%.0f:%s:%s", nonce, anchor, phase))
end

local function lock(k)
    return prefix .. "lock_" .. k
end

local function tag(peer, n)
    return tostring(peer) .. ":" .. string.format("%.0f", n)
end

local function newer(n, previous)
    local distance = (n - previous) % modulus
    return distance > 0 and distance < modulus / 2
end

function M.held(k)
    return GlobalsGetValue(lock(k), "") ~= ""
end

-- One in-progress operation and a monotonically advancing receipt per owner.
-- Cancellation before delivery of the original request also leaves a receipt.
function M.claim(peer, k, n)
    local key = "receipt_" .. peer
    local old = record(key)
    if old then
        if not old.nonce then return "busy" end
        if n == old.nonce then
            if old.k ~= k or old.phase == "cancel" then return "invalid" end
            if old.phase == "spent" then return "used" end
            if old.phase ~= "held" then return "busy" end
        elseif old.phase == "held" then
            return "busy"
        elseif not newer(n, old.nonce) then
            return "invalid"
        end
    end
    local holder = GlobalsGetValue(lock(k), "")
    if holder ~= "" and holder ~= tag(peer, n) then return "busy" end
    GlobalsSetValue(lock(k), tag(peer, n))
    write(key, k, n, "held")
    return "granted"
end

-- Only a positive owner result commits a charge. An explicit no-effect
-- cancellation releases it. Duplicates receive the stored decision.
function M.settle(peer, k, n, success, same_anchor, spend)
    local key = "receipt_" .. peer
    local old = record(key)
    if old and not old.nonce then return end
    if not old or old.nonce ~= n then
        if success then return end
        if old and (old.phase == "held" or not newer(n, old.nonce)) then
            -- A delayed cancel never affects a different outstanding operation.
            return k, "cancel", false
        end
        write(key, k, n, "cancel")
        return k, "cancel", false
    end
    if not same_anchor(k, old.k) then return end
    local anchor = old.k
    local first = old.phase == "held"
    local phase = old.phase
    if first then
        if GlobalsGetValue(lock(anchor), "") ~= tag(peer, n) then return end
        phase = success and "spent" or "cancel"
        if success then spend(anchor) end
        write(key, anchor, n, phase)
    end
    if phase ~= "spent" and phase ~= "cancel" then return end
    if GlobalsGetValue(lock(anchor), "") == tag(peer, n) then
        GlobalsSetValue(lock(anchor), "")
    end
    return anchor, phase, first
end

-- The owner journals the boundary of the actual engine callback separately.
-- An interrupted 'applying' state has no proof either way. Never replay it.
function M.pending()
    return record("local_" .. ctx.my_id)
end

function M.journal(k, n, phase)
    write("local_" .. ctx.my_id, k, n, phase)
end

function M.clear(n)
    local p = M.pending()
    if p and p.nonce == n then GlobalsSetValue(prefix .. "local_" .. ctx.my_id, "") end
end

return M
