-- A remote heart is a reason to veto "alive". It is never a restore offer.
local M={}
local binding="ew_foxy_local_heart_v1"

function M.heart(e)
    return e and e~=0 and EntityGetIsAlive(e) and EntityHasTag(e,"heart_statue")
end

local function identity(cert)
    return table.concat({cert.scope,tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) or 0,
        cert.nonce,cert.digest,cert.rows},"/")
end

-- Private local stamp on this death's entity, not on the transferable items.
function M.bind(e,cert)
    if cert and M.heart(e) then
        EntityAddComponent2(e,"VariableStorageComponent",{_tags=binding..",ew_remove_on_send",
            name=binding,value_string=identity(cert)})
    end
end

-- Only on local spawn. A flag alone, old body blob or remotely observed
-- statue is not evidence that this character owns that death.
function M.restore_flag(ctx,escrow,scope)
    local p=ctx.my_player
    local e=p and p.entity
    local opt=ctx.proxy_opt
    if not ctx.ready or ctx.run_ended or not ctx.my_id or p==nil or p.peer_id~=ctx.my_id
        or ctx.players[ctx.my_id]~=p or not opt.no_notplayer or opt.perma_death or opt.pvp
        or not M.heart(e) or not EntityHasTag(e,"ew_notplayer") or EntityHasTag(e,"ew_client")
        or EntityHasTag(e,"player_unit") or GameHasFlagRun("ew_flag_notplayer_active")
        or GameHasFlagRun("ew_foxy_timeout_ghost") or GameHasFlagRun("ew_kill_player")
        or GameHasFlagRun("ending_game_completed") then return false end
    local c=EntityGetFirstComponentIncludingDisabled(e,"VariableStorageComponent",binding)
    if not c or c==0 then return false end
    local cert=escrow.read(scope,GlobalsGetValue("ew_local_player_dead",""))
    if not cert or ComponentGetValue2(c,"value_string")~=identity(cert) then return false end
    GameAddFlagRun("ew_flag_notplayer_active")
    print("Foxy EW: restored dead flag for matched local heart and inventory proof")
    return true
end

-- Host display derived from the current owner's dated offer. A newly
-- spawned replica may have a temporary living status. Never expose its
-- rescue button on an unproven, expired or disconnected report.
function M.row(row,p,rec,now,waiting)
    if p.dc then row.form,row.token="offline",""; return end
    if waiting or (rec and rec.received and (now<rec.received or now-rec.received>9)) then
        row.form,row.reason,row.token="unknown","recovering",""
        return
    end
    if M.heart(p.entity) and (row.form=="alive" or row.form=="unknown") then
        row.form,row.reason,row.token="heart","conflict",""
    end
end

return M
