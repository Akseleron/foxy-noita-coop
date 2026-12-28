-- Keep vanilla effects/healing/pickup sound. In shared-income mode the wallet
-- delta is escrowed until the host commits a unique pickup. Wallet spending
-- never enters the shared ledger.
local vanilla_pickup = item_pickup
local function token(entity)
    for _, c in ipairs(EntityGetComponentIncludingDisabled(entity, "VariableStorageComponent") or {}) do
        if ComponentGetValue2(c, "name") == "ew_foxy_gold_id" then
            return ComponentGetValue2(c, "value_string")
        end
    end
    return ""
end
function item_pickup(item, picker, name)
    local id = token(item)
    local wallet = EntityGetFirstComponent(picker, "WalletComponent")
    local before = wallet and ComponentGetValue2(wallet, "money")
    vanilla_pickup(item, picker, name)
    if type(before) ~= "number" then return end
    local after = ComponentGetValue2(wallet, "money")
    if type(after) ~= "number" or after <= before then return end

    -- The success flag is a synchronous cross-state handshake, not a return
    -- value (EW CrossCall wrappers need not return their Lua result).
    GlobalsSetValue("ew_foxy_gold_accepted_v2", "0")
    pcall(CrossCall, "ew_foxy_gold_pickup_v2", id, item, picker, after - before)
    if GlobalsGetValue("ew_foxy_gold_accepted_v2", "0") == "1" then
        ComponentSetValue2(wallet, "money", before)
    end
end
