-- PvP awards are separate from shared nugget income. The victim is the
-- owner of the source wallet. Its paired reliable death and award messages
-- share one ordered FEW5 stream for the current run.
local M = {}
local MAX = 2147483647 -- WalletComponent.money is a signed int.
local key = "ew_foxy_pvp_due_v5"
local due

function M.positive(n)
    return type(n) == "number" and n > 0 and n <= MAX and n == math.floor(n)
end

local function enabled()
    local pct = ctx.proxy_opt.pvp_kill_steal
    return not ctx.run_ended and not ctx.proxy_opt.share_gold and M.positive(pct) and pct <= 100
end

local function wallet()
    local body = ctx.my_player and ctx.my_player.entity
    if not body or body == 0 or not EntityGetIsAlive(body) then return end
    local id = EntityGetFirstComponentIncludingDisabled(body, "WalletComponent")
    if not id or id == 0 then return end
    local money = ComponentGetValue2(id, "money")
    if money == 0 or M.positive(money) then return id, money end
end

local function balance()
    if due == nil then due = tonumber(GlobalsGetValue(key, "0")) or 0 end
    return due
end

local function save(value)
    due = value
    GlobalsSetValue(key, string.format("%.0f", value))
end

function M.tick(opponent)
    if balance() <= 0 or ctx.run_ended or not ctx.my_player or ctx.my_player.currently_polymorphed then return end
    local id, money = wallet()
    if not id or money == MAX then return end
    local paid = math.min(due, MAX - money)
    ComponentSetValue2(id, "money", money + paid)
    save(due - paid)
    GamePrint((GameTextGetTranslatedOrNot("$current_language") == "русский"
        and "Награда за победу в PvP +" or "PvP bounty +") .. tostring(paid)
        .. (opponent and (" (" .. tostring(opponent) .. ")") or ""))
end

function M.award(killer, amount, floor, death_floor)
    local victim = ctx.rpc_peer_id
    if not enabled() or killer ~= ctx.my_id or victim == killer or not ctx.rpc_player_data
        or not M.positive(amount) or not M.positive(floor) or floor ~= death_floor then return end
    local receipt = "ew_foxy_pvp_paid_v5_" .. victim
    if floor <= (tonumber(GlobalsGetValue(receipt, "0")) or 0) then return end
    GlobalsSetValue(receipt, tostring(floor))
    save(balance() + amount)
    M.tick(ctx.rpc_player_data.name)
end

function M.on_death(killer, floor, send)
    if not enabled() or not killer or killer == ctx.my_id or not M.positive(floor) then return end
    local winner = ctx.players[killer]
    if not winner then return end
    local id, money = wallet()
    if not id or money == 0 then return end
    -- Preserve the displayed 4.17 rounding. Computing both integer amounts
    -- from the same value also fixes 10 * 33% becoming 6 + 3.
    local amount = math.ceil(money * ctx.proxy_opt.pvp_kill_steal / 100)
    send(killer, amount, floor)
    if not ctx.proxy_opt.dont_steal then
        ComponentSetValue2(id, "money", money - amount)
        local ru = GameTextGetTranslatedOrNot("$current_language") == "русский"
        GamePrint((ru and "Потеряно золота в PvP" or "Gold lost in PvP") .. " -" .. tostring(amount)
            .. " (" .. tostring(winner.name) .. ")")
    end
end

return M
