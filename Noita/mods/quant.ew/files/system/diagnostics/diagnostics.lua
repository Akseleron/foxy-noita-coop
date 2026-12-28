-- Named, directed probes leave the EW RPC numbering unchanged.
-- No diagnostic traffic when everyone has the panel closed.
local function probe(peer,key,value)
    if net.send_to_peer then return net.send_to_peer(peer,key,value,false) end
    net.send(key,value,false)
end
local M={}
local request="foxy.ew.diagnostics.request.v1"
local echo="foxy.ew.diagnostics.echo.v1"
local PERIOD,TIMEOUT,HISTORY=1.5,5,12
local gui=GuiCreate()
local open,page,load_view=false,1,false
local rows,last_probe,last_cursor,serial={},nil,nil,0
local fps,last_frame,last_fps_time
local rate_window,rate_count=nil,0
local MAX_PEERS=256

local function clock()
    if not GameGetRealWorldTimeSinceStarted then return nil end
    local ok,t=pcall(GameGetRealWorldTimeSinceStarted)
    if ok and type(t)=="number" and t>=0 and t<1e10 then return t end
end
local function active() return ctx.ready and not ctx.run_ended and type(ctx.my_id)=="string" end
local function peer_ok(peer)
    local p=type(peer)=="string" and #peer<=64 and ctx.players and ctx.players[peer]
    return p and peer~=ctx.my_id and not p.dc
end
local function valid_id(x) return type(x)=="number" and x>=1 and x<2^31 and x%1==0 end
local function valid_fps(x) return type(x)=="number" and x>=0 and x<=1000 end
-- foxy_version is loaded before this module. The engine does not expose
-- mod.xml as a gameplay script and logs an error even inside pcall.
local function get_row(peer)
    if not rows[peer] then
        local count=0; for _ in pairs(rows) do count=count+1 end
        if count>=MAX_PEERS then return end
        rows[peer]={history={}}
    end
    return rows[peer]
end
local function sample_fps(now)
    local frame=GameGetFrameNum()
    if not last_fps_time or now<last_fps_time or frame<last_frame then
        last_fps_time,last_frame,fps=now,frame,nil
    elseif now-last_fps_time>=1 then
        fps=math.min(1000,math.max(0,math.floor((frame-last_frame)/(now-last_fps_time)+0.5)))
        last_fps_time,last_frame=now,frame
    end
    return fps or false
end
-- Only sample contiguous local frames while the panel is visible. The
-- timestamp of the last received position is not the age of a remote frame.
local link_serial,last_query=0,nil
local local_view={}
local function clear_view()
    local_view={}
    if ctx.proxy_opt then ctx.proxy_opt.foxy_link_answer=nil end
end
local function set_open(value)
    open=value==true
    page,load_view=1,false
    clear_view()
    if not open then for _,r in pairs(rows) do r.pending=nil end end
end
local function frame_sample(s,frame,now)
    if not s.prev then
        s.samples,s.start,s.index,s.p95={},now,0,nil
    else
        local dt=now-s.prev
        if dt>0 then
            s.index=s.index%120+1
            s.samples[s.index]=dt
        end
        if now-s.start>=1 then
            local n=#s.samples
            s.p95=nil
            if n>=10 then
                table.sort(s.samples)
                s.p95=math.floor(1000*s.samples[math.ceil(0.95*n)]+0.5)
            end
            s.samples,s.start,s.index={},now,0
        end
    end
    s.frame,s.prev=frame,now
end
local function linked()
    return not ctx.is_host and ctx.proxy_opt and peer_ok(ctx.host_id)
        and not ctx.proxy_opt.foxy_recovering and not ctx.recovery_guard_active
end
local function sample_view(now)
    local s=local_view
    local frame=GameGetFrameNum()
    if s.prev and (now<s.prev or now-s.prev>=2 or frame~=s.frame+1 or s.host~=ctx.host_id) then
        clear_view()
        s=local_view
    end
    s.host=ctx.host_id
    frame_sample(s,frame,now)
    if not linked() then
        s.pending,s.response,s.rtt,s.requested=nil,nil,nil,nil
        return
    end
    local answer=ctx.proxy_opt.foxy_link_answer
    if answer then
        ctx.proxy_opt.foxy_link_answer=nil
        if s.pending and now-s.requested<2 and type(answer)=="string" and #answer<=22 then
            local token,transport,ms=answer:match("^(%d+):(%l+):(%d+)$")
            if token==tostring(s.pending) and (transport=="quic" or transport=="steam")
                and #ms<=5 and tonumber(ms)<=60000 then
                s.response,s.pending=s.requested,nil
                s.rtt,s.transport=tonumber(ms),transport=="quic" and "QUIC" or "Steam"
            end
        end
    end
    -- Responses cannot outlive the local query. One bounded slot in both
    -- directions, with no request to a remote game or additional peer data.
    if s.requested and now-s.requested<(s.pending and 2 or 1) then return end
    if last_query and now>=last_query and now-last_query<1 then return end
    last_query=now
    link_serial=link_serial%2147483646+1
    s.pending,s.requested=link_serial,now
    if net.proxy_send then
        pcall(net.proxy_send,"foxy_link_query",link_serial)
        -- A busy frame can cross the start-to-start boundary while the
        -- bridge is still working. Limit the next request from completion.
        last_query=clock() or now
    end
end
local function view_text(now,ru)
    local s=local_view
    local unit=ru and " мс" or " ms"
    local fresh=s.prev and now>=s.prev and now-s.prev<2
    local frame=(ru and "Кадр p95 " or "Frame p95 ")..(fresh and s.p95 and s.p95..unit or "-")
    if ctx.is_host then return frame..(ru and " | Я хост" or " | Local host") end
    local valid=fresh and linked() and s.host==ctx.host_id and s.response
        and now>=s.response and now-s.response<2
    return frame..(ru and " | RTT сети до хоста " or " | Network RTT to host ")
        ..(valid and s.transport.." "..s.rtt..unit or "-")
end
local function record(r,success)
    local h=r.history
    h[#h+1]=success
    if #h>HISTORY then table.remove(h,1) end
end
local function expire(r,now)
    if r.pending and now-r.pending.sent>=TIMEOUT then
        r.pending=nil
        record(r,false)
    end
end
local function finish(peer,msg,now)
    if not active() or not open or not peer_ok(peer) or type(msg)~="table"
        or msg[1]~=ctx.my_id or not valid_id(msg[2]) then return end
    local r=rows[peer]
    if not r or not r.pending or r.pending.id~=msg[2] then return end
    expire(r,now)
    if not r.pending then return end
    local elapsed=now-r.pending.sent
    if elapsed<0 or elapsed>=TIMEOUT then return end
    r.pending=nil
    r.rtt=math.floor(elapsed*1000+0.5)
    r.last_reply=now
    r.peer_fps=valid_fps(msg[3]) and math.floor(msg[3]+0.5) or nil
    if type(msg[4])=="string" and #msg[4]<=20 and msg[4]:match("^%d+%.%d+[%d%.]*$") then
        r.version=msg[4]
    end
    record(r,true)
end
net.net_handling.mod[echo]=function(peer,msg)
    local now=clock()
    if now then finish(peer,msg,now) end
end
net.net_handling.mod[request]=function(peer,msg)
    if not active() or not peer_ok(peer) or type(msg)~="table"
        or msg[1]~=ctx.my_id or not valid_id(msg[2]) then return end
    local now=clock()
    if not now then return end
    local r=get_row(peer)
    if not r or (r.last_request and now-r.last_request<1)
        or r.last_request_id==msg[2] then return end
    -- Limit response work under large or badly behaved lobbies.
    if not rate_window or now-rate_window>=1 or now<rate_window then
        rate_window,rate_count=now,0
    end
    if rate_count>=4 then return end
    rate_count=rate_count+1
    r.last_request,r.last_request_id=now,msg[2]
    probe(peer,echo,{peer,msg[2],sample_fps(now),ctx.foxy_version})
end
local function peers()
    local list={}
    for peer,p in pairs(ctx.players or {}) do
        if type(peer)=="string" and #peer<=64 and p then list[#list+1]=peer end
    end
    table.sort(list)
    return list
end
local function reset()
    clear_view()
    last_query=nil
    rows,last_probe,last_cursor={},nil,nil
    fps,last_frame,last_fps_time=nil,nil,nil
    rate_window,rate_count=nil,0
    page,load_view=1,false
end
function M.on_world_initialized() reset() end
local function tick(now)
    sample_fps(now)
    -- Bounded diagnostics-only history; disconnect invalidates in-flight probes.
    for peer,r in pairs(rows) do
        local p=ctx.players and ctx.players[peer]
        if not p or p.dc then rows[peer]=nil else expire(r,now) end
    end
    if not open or ctx.is_inventory_open or ctx.is_texting then
        if local_view.prev then clear_view() end
        return
    end
    sample_view(now)
    if ctx.recovery_guard_active or (ctx.proxy_opt and ctx.proxy_opt.foxy_recovering) then
        for _,r in pairs(rows) do r.pending=nil end
        return
    end
    if last_probe and now-last_probe<PERIOD then return end
    local list=peers()
    local target
    for _,peer in ipairs(list) do
        if peer_ok(peer) and (not target or (last_cursor and target<=last_cursor and peer>last_cursor)) then
            local r=get_row(peer)
            if r and not r.pending then target=peer end
        end
    end
    if target then
        local r=get_row(target)
        serial=serial%2147483646+1
        last_probe,last_cursor=now,target
        r.pending={id=serial,sent=now}
        probe(target,request,{target,serial})
    else last_probe=now end
end
function M.on_world_update()
    if not active() then
        if local_view.prev then clear_view() end
        return
    end
    local now=clock()
    if now and (open or not last_fps_time or now-last_fps_time>=1) then tick(now) end
end
local function clean_name(p,id)
    local name=type(p.name)=="string" and p.name or id
    name=name:gsub("[%z\1-\31\127]","?"):sub(1,48)
    if #name==48 then name=name:gsub("[\128-\255]+$","").."…" end
    return name
end
local function age(t,now)
    if type(t)~="number" or t~=t or t<0 or t>now then return nil end
    return now-t
end
-- A "position" here is a local creation or a valid remote application.
-- Gaps measure time between samples on this PC, never transport latency.
local function activity(p,now,ru,fps_label)
    local prefix=" | FPS "..fps_label
    if p.dc then return prefix,ru and "Отключён" or "Offline" end
    if ctx.recovery_guard_active or (ctx.proxy_opt and ctx.proxy_opt.foxy_recovering) then
        return prefix,ru and "Ждём связи с хостом" or "Waiting for host"
    end
    local v=p.foxy_load
    if not v or now<v.at or now-v.at>=6
        or (ctx.foxy_load_paused_at and v.at-v.duration<=ctx.foxy_load_paused_at) then
        return prefix,ru and "Сбор данных за 5 с..." or "Collecting a 5 s sample..."
    end
    local hz=v.count>0 and v.hz==0 and "<1" or tostring(v.hz)
    local gap=v.gap<0 and "-" or tostring(v.gap)
    if ru then
        return prefix.." | Поз. "..hz.."/с | Пауза до "..gap.." мс",
            "Выстрелы "..v.casts.." | Снаряды "..v.projectiles.." | Пик "..v.peak.."/кадр"
    end
    return prefix.." | Poses "..hz.."/s | Max gap "..gap.." ms",
        "Casts "..v.casts.." | Projectiles "..v.projectiles.." | Peak "..v.peak.."/frame"
end
local function row_text(peer,p,now,ru,workload_width)
    local mine=peer==ctx.my_id
    local r=rows[peer]
    local sync=not mine and age(p.foxy_diag_last_sync,now)
    local reply=r and age(r.last_reply,now)
    local stalled=not mine and ((sync and sync>=8) or (not sync and reply and reply>=20))
    local status=p.dc and (ru and "Откл." or "Offline") or stalled and (ru and "Задержка" or "Stalled")
        or (not mine and not sync and not reply) and (ru and "Нет данных" or "No data")
        or (ru and "Связь" or "Online")
    local peer_fps
    if mine then
        peer_fps=fps
    elseif not p.dc and not ctx.recovery_guard_active and not (ctx.proxy_opt and ctx.proxy_opt.foxy_recovering) then
        local fps_age=age(p.foxy_diag_fps_at,now)
        -- Prefer the one-second probe sample while fresh. Movement FPS
        -- refreshes even at constant speed every 120 simulation frames.
        if reply and reply<=TIMEOUT+PERIOD and r.peer_fps then
            peer_fps=r.peer_fps
        elseif not stalled and fps_age and valid_fps(p.fps) and p.fps>0
            and fps_age<=math.max(TIMEOUT+PERIOD,120/p.fps+PERIOD) then
            peer_fps=p.fps
        end
    end
    local fps_label=valid_fps(peer_fps) and tostring(math.floor(peer_fps+0.5)) or "-"
    local prefix=p.foxy_diag_slot and ("#"..p.foxy_diag_slot.." ") or ""
    local host=(peer==ctx.host_id or (mine and ctx.is_host)) and (ru and " [хост]" or " [host]") or ""
    if workload_width then
        local activity_line,counts=activity(p,now,ru,fps_label)
        local suffix=host..activity_line
        local name_width=math.min(84,workload_width-GuiGetTextDimensions(gui,suffix))
        return ctx.hud.name(gui,prefix..(p.name or peer),name_width)..suffix,counts
    end
    local name=ctx.hud and ctx.hud.name(gui,prefix..(p.name or peer),84) or prefix..clean_name(p,peer)
    name=name..host
    local integrity=ctx.foxy_integrity_peers and ctx.foxy_integrity_peers[peer]
    local ver=mine and ctx.foxy_version or (r and r.version)
    if not ver and type(integrity)=="table" and type(integrity.version)=="string"
        and #integrity.version<=20 and integrity.version:match("^%d+%.%d+[%d%.]*$") then ver=integrity.version end
    local integrity_label=""
    if not mine and type(integrity)=="table" then
        if integrity.status=="verified" then integrity_label=ru and " | сверено" or " | verified"
        elseif integrity.status=="mismatch" then integrity_label=ru and " | разн." or " | mismatch"
        elseif integrity.status=="unverified" then integrity_label=ru and " | не св." or " | unverified" end
    end
    local timeouts,total=0,0
    if r then for _,ok in ipairs(r.history) do total=total+1; if not ok then timeouts=timeouts+1 end end end
    local ping=r and reply and reply<=TIMEOUT+PERIOD and not p.dc and tostring(r.rtt) or "-"
    local summary=name.." | "..status..(ver and " | v"..ver or "")..integrity_label
    local values="FPS "..fps_label
    if not mine then values=values.." | RTT "..ping..(ru and " мс" or " ms") end
    if mine and ctx.proxy_opt and ctx.proxy_opt.foxy_net_kib then
        values=values..(ru and " | очередь " or " | queue ")..ctx.proxy_opt.foxy_net_kib
            ..(ru and " КиБ, " or " KiB, ")..string.format("%.1f",(ctx.proxy_opt.foxy_net_oldest or 0)/1000)
            ..(ru and " с" or " s")
    end
    if not mine then
        values=values..(ru and " | синхр. " or " | sync ")..(sync and string.format(ru and "%.1f с" or "%.1f s",sync) or "-")
            ..(ru and " | без отв. " or " | no reply ")..timeouts.."/"..total
    end
    return summary,values
end
-- Keep the warning visible even if the outage started in the inventory.
-- The local damage callback does not override an authoritative party death.
local lost_at
local function recovery_notice(ru,w)
    local now=clock()
    local waiting=ctx.proxy_opt and ctx.proxy_opt.foxy_recovering
    local held=not waiting and not ctx.recovery_guard_active
        and (ctx.recovery_held_primary or (ctx.recovery_trigger and ctx.recovery_trigger.held)
            or (ctx.recovery_actions and ctx.recovery_actions.held))
    if ctx.is_host or not (waiting or ctx.recovery_guard_active or held) then
        lost_at=nil
        return
    end
    if held then
        lost_at=nil
        local text=ru and "Отпустите кнопку огня для нового выстрела" or "Release fire to shoot again"
        if ctx.recovery_held_primary then
            text=ru and "Отпустите ЛКМ для нового выстрела" or "Release LMB to fire again"
        elseif ctx.recovery_actions and ctx.recovery_actions.held then
            text=ru and "Отпустите кнопку действия и нажмите снова" or "Release the action button and press again"
        end
        local tw=GuiGetTextDimensions(gui,text)
        GuiColorSetForNextWidget(gui,1,0.82,0.36,1)
        GuiText(gui,math.max(2,(w-tw)/2),w<500 and 36 or 9,text)
        return
    end
    if not lost_at or (now and now<lost_at) then lost_at=now end
    local caption
    if waiting then
        caption=ru and "Восстанавливаем связь" or "Reconnecting to host"
        if now then
            local elapsed=math.floor(now-lost_at)
            caption=caption.."  "..string.format("%d:%02d",math.floor(elapsed/60),elapsed%60)
        end
    else
        caption=ru and "Связь восстановлена" or "Host reconnected"
    end
    local hint=ctx.recovery_guard_protected
        and (ru and "Пауза | защита от урона" or "Paused | damage shield")
        or (ru and "Действия на паузе" or "Actions paused")
    local function line(text,y,r,g,b)
        local tw=GuiGetTextDimensions(gui,text)
        GuiColorSetForNextWidget(gui,r,g,b,1)
        GuiText(gui,math.max(2,(w-tw)/2),y,text)
    end
    local y=w<500 and 36 or 9
    line(caption,y,waiting and 1 or 0.53,waiting and 0.82 or 1,waiting and 0.36 or 0.64)
    line(hint,y+12,0.82,0.91,1)
end
function M.on_world_update_post()
    if not active() then lost_at=nil;return end
    local ru=GameTextGetTranslatedOrNot("$current_language")=="русский"
    GuiStartFrame(gui)
    local w,h=GuiGetScreenDimensions(gui)
    recovery_notice(ru,w)
    if ctx.is_inventory_open or ctx.is_texting then return end
    if ctx.hud.button(gui,879900,math.max(0,w-76),h-24,ru and "Диагностика" or "Network") then
        set_open(not open)
    end
    if not open then return end
    local now=clock()
    local x=math.max(8,w-294)
    if not now then GuiText(gui,x,h-38,ru and "Нет точных часов RTT" or "RTT clock unavailable"); return end
    local list=peers()
    local capacity=math.max(1,math.min(8,math.floor((h-108)/26)))
    local pages=math.max(1,math.ceil(#list/capacity))
    page=math.max(1,math.min(page,pages))
    local first,last=(page-1)*capacity+1,math.min(#list,page*capacity)
    local height=28+math.max(0,last-first+1)*26+(pages>1 and 14 or 0)
    local y=h-38-height
    ctx.hud.panel(gui,879903,x,y,w-x-10,height)
    GuiColorSetForNextWidget(gui,1,0.82,0.36,1)
    GuiText(gui,x,y,ctx.hud.line(gui,view_text(now,ru),w-x-10))
    y=y+14
    local label=load_view and (ru and "Связь" or "Network") or (ru and "Нагрузка" or "Activity")
    local tab_x=w-16-GuiGetTextDimensions(gui,label)
    if ctx.hud.button(gui,879904,tab_x,y,label) then load_view=not load_view end
    local caption=load_view and (ru and "Позиции и выстрелы за 5 с на этом ПК"
        or "Poses and shots over 5 s on this PC")
        or (ru and "RTT игры | Синхр. с последней позиции" or "Game RTT | Sync age since last position")
    GuiColorSetForNextWidget(gui,0.82,0.91,1,1)
    GuiText(gui,x,y,ctx.hud.line(gui,caption,tab_x-x-8))
    y=y+14
    if pages>1 then
        if ctx.hud.button(gui,879901,x,y,"<") then page=math.max(1,page-1) end
        GuiText(gui,x+12,y,tostring(page).."/"..pages)
        if ctx.hud.button(gui,879902,x+40,y,">") then page=math.min(pages,page+1) end
        y=y+14
    end
    for i=first,last do
        local peer=list[i]
        local a,b=row_text(peer,ctx.players[peer],now,ru,load_view and w-x-10)
        GuiText(gui,x,y,ctx.hud.line(gui,a,w-x-10))
        GuiColorSetForNextWidget(gui,0.82,0.91,1,1)
        GuiText(gui,x,y+11,ctx.hud.line(gui,b,w-x-10))
        y=y+26
    end
end

-- Small read-only surface for tests and future UI consumers, no gameplay.
M.tick=tick
M.row_text=row_text
M.set_open=set_open
M.view_text=view_text
return M
