local policy=dofile_once("mods/quant.ew/files/system/admin_tools/policy.lua")
local spectate=dofile_once("mods/quant.ew/files/system/spectate/spectate.lua")
local rpc=net.new_rpc_namespace_with_id("foxy_admin_tools_v1_",true)
local M={}
local gate=policy.new()
local gui=GuiCreate()
local ready,pending={},{}
local panel
local notice
local token,last_entity,last_host,last_alive,last_announce
local seq=0
local was_paused=false
local function paused()
    return ctx.ready==false or ctx.recovery_guard_active or ctx.proxy_opt.foxy_recovering
        or net.connect_failed or net.connection_lost
end
local function live(e) return type(e)=="number" and e~=0 and EntityGetIsAlive(e) end
local function enabled()
    return ctx.my_player and not net.connect_failed and not net.connection_lost
        and not ctx.run_ended and not ctx.proxy_opt.pvp
        and not ctx.proxy_opt.perma_death and not GameHasFlagRun("ending_game_completed")
        and not GameHasFlagRun("ew_kill_player")
end
local function connected(id)
    local p=ctx.players[id]
    return p and not p.dc and p
end
local function living(p)
    if not p or not live(p.entity) or p.dc or (p.status and p.status.is_alive==false) then return false end
    local e=p.entity
    if EntityHasTag(e,"heart_statue") or EntityHasTag(e,"ew_notplayer")
        or EntityHasTag(e,"polymorphed") or EntityHasTag(e,"polymorphed_player") then return false end
    if p==ctx.my_player and GameHasFlagRun("ew_flag_notplayer_active") then return false end
    return true
end
local function refresh_token()
    local e=ctx.my_player and ctx.my_player.entity
    local alive=living(ctx.my_player)
    if token==nil or last_entity~=e or last_host~=ctx.host_id or alive~=last_alive then
        local n=(tonumber(GlobalsGetValue("ew_foxy_admin_session_seq","0")) or 0)+1
        GlobalsSetValue("ew_foxy_admin_session_seq",tostring(n))
        token=tostring(n)..":"..tostring(e)..":"..tostring(GameGetFrameNum())
        last_entity,last_host,last_alive=e,ctx.host_id,alive
        last_announce=nil
    end
    return token,alive
end
local function runkey()
    local scope=tonumber(SessionNumbersGetValue and SessionNumbersGetValue("NEW_GAME_PLUS_COUNT") or 0) or 0
    return tostring(StatsGetValue("world_seed") or "")..":"..tostring(ctx.proxy_opt.world_num or 0)
        ..(scope>0 and (":"..scope) or "")
end
local function local_message(ru,en)
    GamePrint(GameTextGetTranslatedOrNot("$current_language")=="русский" and ru or en)
end
local function terrain_clear(x,y)
    if not DoesWorldExistAt or not RaytracePlatforms or not DoesWorldExistAt(x-12,y-18,x+12,y+16) then return false end
    -- Body clearance: four edge traces and central vertical/horizontal traces.
    for _,d in ipairs({{-8,-14,8,-14},{-8,8,8,8},{-8,-14,-8,8},{8,-14,8,8},{-8,-2,8,-2},{0,-14,0,8}}) do
        if RaytracePlatforms(x+d[1],y+d[2],x+d[3],y+d[4]) then return false end
    end
    -- Require nearby solid support; never send a player into an unloaded void.
    return RaytracePlatforms(x-4,y+8,x-4,y+16) or RaytracePlatforms(x+4,y+8,x+4,y+16)
end
local function teleport(destination,destination_token)
    local me,dst=ctx.my_player,connected(destination)
    if destination==ctx.my_id or not living(me) or not living(dst) then return false end
    local ready_dst=ready[destination]
    if not ready_dst or ready_dst.token~=destination_token or not ready_dst.alive
        or GameGetFrameNum()-ready_dst.frame>360 then return false end
    local sx,sy=EntityGetTransform(me.entity)
    local tx,ty=EntityGetTransform(dst.entity)
    if not policy.finite(sx) or not policy.finite(sy) or not policy.finite(tx) or not policy.finite(ty) then return false end
    if not BiomeMapGetSize then return false end
    local width=BiomeMapGetSize()*512
    if not policy.same_world(sx,tx,width) then return false end
    -- Destination is resolved from the owner's actual replica, never raw RPC coordinates.
    -- The peer's cell itself is excluded to avoid stacking; search close offsets.
    for _,dx in ipairs({-18,18,-28,28,-38,38}) do
        for _,dy in ipairs({0,-6,6,-12,12}) do
            local x,y=tx+dx,ty+dy
            if policy.same_world(sx,x,width) and terrain_clear(x,y) then
                EntitySetTransform(me.entity,x,y)
                local c=EntityGetFirstComponentIncludingDisabled(me.entity,"CharacterDataComponent")
                if c and c~=0 then ComponentSetValue2(c,"mVelocity",0,0) end
                spectate.reset_camera()
                return true
            end
        end
    end
    return false
end
local function execute(op,dst,destination_token)
    if op=="camera" then spectate.reset_camera();return true end
    if not living(ctx.my_player) then return false end
    if op=="teleport" then return teleport(dst,destination_token) end
    if op=="resync" then
        -- Only owner publishes a current authoritative snapshot. No local
        -- inventory reconstruction, refresh via de/serialize, or world overwrite.
        local recovery=dofile_once("mods/quant.ew/files/system/inventory_recovery/inventory_recovery.lua")
        return recovery.announce()
    end
    return false
end
rpc.opts_reliable()
rpc.opts_everywhere()
function rpc.announce(t,a,key,sample)
    if not enabled() or not connected(ctx.rpc_peer_id)
        or type(t)~="string" or t=="" or #t>96 or type(a)~="boolean" or key~=runkey()
        or not policy.finite(sample) or sample%1~=0 or sample<0 then return end
    ready[ctx.rpc_peer_id]={token=t,alive=a,frame=GameGetFrameNum(),sample=sample}
end
rpc.opts_reliable()
rpc.opts_everywhere()
function rpc.command(target,t,nonce,op,dst,destination_token,key,sample)
    if not enabled() or key~=runkey() or not connected(ctx.rpc_peer_id) then return end
    if target~=ctx.my_id or ctx.rpc_peer_id~=ctx.host_id then return end
    local own,alive=refresh_token()
    local ok,reason=gate:receive(ctx.rpc_peer_id,ctx.host_id,target,ctx.my_id,t,own,nonce,op,
        op=="camera" or alive,GameGetFrameNum())
    if not ok then
        -- Only a validated, fresh command can reach this rate limit.
        -- Answer it instead of leaving the row pending for 300 frames.
        if reason=="rate" then net.rpc_to(ctx.host_id,rpc.result,t,nonce,op,false,"rate") end
        return
    end
    -- Consume a genuine host nonce above even when we refuse the move.
    -- A queued click must not teleport or publish an old body on reconnect.
    if was_paused or paused() then
        net.rpc_to(ctx.host_id,rpc.result,t,nonce,op,false,"recovering")
        return
    end
    if op=="teleport" and not policy.recent(sample,GameGetFrameNum()) then
        net.rpc_to(ctx.host_id,rpc.result,t,nonce,op,false,"expired")
        return
    end
    local success,result=pcall(execute,op,dst,destination_token)
    net.rpc_to(ctx.host_id,rpc.result,t,nonce,op,success and result==true)
end
rpc.opts_reliable()
rpc.opts_everywhere()
function rpc.result(t,nonce,op,ok,reason)
    if not ctx.is_host or not enabled() then return end
    local p=pending[ctx.rpc_peer_id]
    if p and p.token==t and p.nonce==nonce and p.op==op and type(ok)=="boolean" then
        pending[ctx.rpc_peer_id]=nil
        notice={peer=ctx.rpc_peer_id,op=op,ok=ok,reason=reason,until_frame=GameGetFrameNum()+240}
        local who=tostring(ctx.players[ctx.rpc_peer_id] and ctx.players[ctx.rpc_peer_id].name or ctx.rpc_peer_id)
        local_message((ok and "Выполнено: " or "Не выполнено (небезопасно/недоступно): ")..who,
            (ok and "Completed: " or "Rejected (unsafe/unavailable): ")..who)
    end
end
local function host_command(id,op,dst,t,destination_token)
    local actor=ready[id]
    if not ctx.is_host or not enabled() or pending[id] or not actor or actor.token~=t
        or not connected(id) or GameGetFrameNum()-actor.frame>360 then return end
    seq=(tonumber(GlobalsGetValue("ew_foxy_admin_command_seq","0")) or 0)+1
    if not policy.valid_nonce(seq) then return end
    GlobalsSetValue("ew_foxy_admin_command_seq",tostring(seq))
    pending[id]={token=t,nonce=seq,op=op,until_frame=GameGetFrameNum()+300}
    if not net.rpc_to(id,rpc.command,id,t,seq,op,dst,destination_token,runkey(),actor.sample) then
        pending[id]=nil
        notice={peer=id,op=op,ok=false,reason="unavailable",until_frame=GameGetFrameNum()+240}
    end
end
function M.on_world_initialized()
    ready,pending={},{}
    token,last_announce,notice=nil,nil,nil
    was_paused=false
    if panel then panel.reset() end
end

function M.on_world_update()
    if paused() then was_paused=true;return end
    if not enabled() then return end
    if was_paused then
        token,last_announce=nil,nil
        was_paused=false
    end
    local t,a=refresh_token()
    local now=GameGetFrameNum()
    if not last_announce or now<last_announce or now-last_announce>=120 then
        last_announce=now
        rpc.announce(t,a,runkey(),now)
    end
    for id,p in pairs(ready) do
        if not connected(id) then ready[id]=nil end
    end
    if not ctx.is_host then return end
    for id,p in pairs(pending) do
        local actor=ready[id]
        if p.until_frame<now or not actor or actor.token~=p.token then
            pending[id]=nil
            notice={peer=id,op=p.op,reason="unconfirmed",ok=false,until_frame=now+240}
        end
    end
end
function M.on_client_spawned(id)
    ready[id]=nil
    pending[id]=nil
    last_announce=nil
    if panel then panel.forget(id) end
end

function M.on_world_update_post()
    if not ctx.is_host or not enabled() or ctx.is_inventory_open or ctx.is_texting then
        if panel then panel.cancel() end
        return
    end
    GuiStartFrame(gui)
    if not panel then panel=dofile_once("mods/quant.ew/files/system/admin_tools/panel.lua") end
    panel.draw(gui,ready,pending,living,notice,host_command)
end
return M
