-- Death forms are real entities, not the original wallet. Move the exact
-- current balance at each explicit replacement; the serialized original is
-- an inventory snapshot, not an authoritative wallet after the player dies.
local M={}
local transferred_to
local last_money, was_polied

function M.get(entity)
    if not entity or entity==0 then return nil end
    local c=EntityGetFirstComponentIncludingDisabled(entity,"WalletComponent")
    if c and c~=0 then
        local money=ComponentGetValue2(c,"money")
        if type(money)=="number" then return money end
    end
end

function M.set(entity,money)
    if not entity or entity==0 or type(money)~="number" then return false end
    local c=EntityGetFirstComponentIncludingDisabled(entity,"WalletComponent")
    if not c or c==0 then
        c=EntityAddComponent2(entity,"WalletComponent",{money=money})
    end
    if not c or c==0 then return false end
    ComponentSetValue2(c,"money",money)
    transferred_to=entity
    return true
end

function M.sync(entity,polied,ingestion,apply_income)
    local wallet=EntityGetFirstComponentIncludingDisabled(entity,"WalletComponent")
    if wallet==0 then wallet=nil end
    -- Preserve the upstream fallback for genuine polymorphs. Never replace
    -- an explicitly transferred balance with the old 37-frame sample.
    if wallet and was_polied~=nil and was_polied~=polied
        and transferred_to~=entity and last_money~=nil then
        ComponentSetValue2(wallet,"money",last_money)
    end
    local explicit_transfer=transferred_to==entity
    transferred_to=nil
    was_polied=polied
    if wallet or ingestion then
        if not wallet and last_money~=nil then
            wallet=EntityAddComponent2(entity,"WalletComponent",{money=last_money})
        end
        if wallet and wallet~=0 then
            if not polied or explicit_transfer
                or EntityHasTag(entity,"ew_notplayer") or EntityHasTag(entity,"heart_statue") then
                apply_income(wallet)
            end
            last_money=ComponentGetValue2(wallet,"money")
        end
        return true,last_money
    end
    return false,last_money
end
return M
