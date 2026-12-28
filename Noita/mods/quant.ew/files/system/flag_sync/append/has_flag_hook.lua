local old = HasFlagPersistent
local old_add_flag = AddFlagPersistent
-- A script may import several files with this hook. Keep the engine's
-- original reader for local-only receipts, before the first replacement.
ew_foxy_has_local_progress = ew_foxy_has_local_progress or old

function HasFlagPersistent(flag)
    if EwHasPersistentFlag ~= nil then
        return EwHasPersistentFlag(flag)
    end
    if CrossCall ~= nil then
        return CrossCall("ew_has_flag", flag)
    end
    print("the flag, " .. flag .. " is not being called in a synced way")
    return old(flag)
end

function AddFlagPersistent(flag)
    GameAddFlagRun("ew_pf_" .. flag)
    return old_add_flag(flag)
end
