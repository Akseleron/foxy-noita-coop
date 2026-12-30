-- Remote inventories are visual/replica state only. Request a fresh FULL
-- snapshot from the current authenticated owner; never restore a local
-- player's inventory from a network packet or a stale remote cache.
local M={}
local request_key="foxy.ew.inventory.request.v1"
local response_key="foxy.ew.inventory.response.v1"
local peers, inbox, served={},{},{}
local seq, next_request, next_response, next_announce=0,0,0,0
local incarnation=tostring({}):gsub("table: ","")
local retry_interval, cooldown, audit_interval=180,1200,1800
local max_attempts,max_inbox=3,32
local audit_grace,audit_timeout=600,1200
local function frame() return GameGetFrameNum() end
local function alive(e) return type(e)=="number" and e~=0 and EntityGetIsAlive(e) end
local function valid_peer(id) return type(id)=="string" and #id>0 and #id<=64 and id:match("^[%w_-]+$")~=nil end
local function epoch()
    local seed=tonumber(StatsGetValue("world_seed"))
    if not seed or seed<=0 then return end
    return string.format("%.0f:%.0f",seed,tonumber(ctx.proxy_opt.world_num) or 0)
end
local function ready() return ctx.ready and not ctx.run_ended and not net.connect_failed and epoch()~=nil end
local function remote(peer)
    local p=ctx.players and ctx.players[peer]
    if peer==ctx.my_id or not valid_peer(peer) or not p or p.dc or not alive(p.entity)
        or (ctx.my_player and (p==ctx.my_player or p.entity==ctx.my_player.entity))
        or (ctx.foxy_await_welcome and ctx.foxy_await_welcome[peer])
        or not EntityHasTag(p.entity,"ew_client") then return end
    return p
end
local function owner()
    local p=ctx.my_player
    if not p or not alive(p.entity) or EntityHasTag(p.entity,"ew_client") then return end
    if inventory_helper.has_complete_inventory(p.entity) then return p end
end
local function state(peer,p)
    local s=peers[peer]
    if not s or s.entity~=p.entity then
        s={entity=p.entity,need=true,attempts=0,next=0,last=frame()}
        peers[peer]=s
    end
    return s
end
-- An equal set of peers gives each requester a different first owner.
-- This is evaluated only for the first periodic audit after a full update.
-- New bodies, missing slots and manual requests never wait for their turn.
local function audit_offset(peer)
    local me=ctx.my_id
    if not valid_peer(me) then return 0 end
    local count,preceding=0,0
    for id in pairs(ctx.players) do
        if remote(id) then
            count=count+1
            if (me<peer and me<id and id<peer) or (peer<me and (me<id or id<peer)) then
                preceding=preceding+1
            end
        end
    end
    return math.floor(audit_interval*preceding/math.max(count,1))
end
local function audit_due(peer,s,now)
    if s.need or now-s.last<audit_interval then return false end
    s.audit_at=s.audit_at or s.last+audit_interval+audit_offset(peer)
    if now<s.audit_at then return false end
    local pressure=tonumber(ctx.proxy_opt.foxy_net_pressure) or 0
    return pressure<1 or now-s.audit_at>=audit_grace
end
local function require_repair(s)
    if s.routine and s.pending then
        s.next=math.min(s.next,s.last_attempt+retry_interval)
    end
    s.need=true
    s.routine=nil
end
local function accepted(s,routine)
    s.pending,s.routine=nil,nil
    s.need=false;s.attempts=0;s.next=0;s.last=frame()
    -- Do not accumulate the initial offset on each successful audit.
    s.audit_at=routine and s.last+audit_interval or nil
end
local function valid_token(t)
    return type(t)=="string" and #t>0 and #t<=128 and t:match("^[%w:_%-]+$")~=nil
end
local function valid_item(v)
    if type(v)~="table" then return false end
    for _,n in ipairs({v.slot_x,v.slot_y}) do
        if type(n)~="number" or n~=n or math.abs(n)>4096 or n%1~=0 then return false end
    end
    if type(v.slot_x)~="number" or type(v.slot_y)~="number" then return false end
    if v.peer_id~=nil then return valid_peer(v.peer_id) end
    if v.egg~=nil then return type(v.egg)=="number" and v.egg==v.egg end
    if v.is_wand~=nil and type(v.is_wand)~="boolean" then return false end
    if type(v.data)~="table" or type(v.data[1])~="string" or #v.data[1]==0 or #v.data[1]>2*1024*1024 then return false end
    for i=2,3 do
        local n=v.data[i]
        if n~=nil and (type(n)~="number" or n~=n or math.abs(n)>10000000) then return false end
    end
    return true
end
local function valid_list(v,max)
    if type(v)~="table" or #v>max then return false end
    for k,item in pairs(v) do
        if type(k)~="number" or k%1~=0 or k<1 or k>#v or not valid_item(item) then return false end
    end
    for i=1,#v do if v[i]==nil then return false end end
    return true
end
function M.valid_snapshot(quick,spells,allow_partial)
    if not valid_list(quick,64) or not ((allow_partial and spells==nil) or valid_list(spells,512)) then return false end
    local bytes=0
    for _,list in ipairs({quick,spells}) do
        for _,v in ipairs(list) do
            if type(v.data)=="table" and type(v.data[1])=="string" then bytes=bytes+#v.data[1] end
        end
    end
    return bytes<=8*1024*1024
end
local function snapshot()
    local p=owner()
    if not p then return end
    local ok,quick,spells=pcall(player_fns.serialize_items,p)
    if ok and M.valid_snapshot(quick,spells,false) then return quick,spells end
end
local function apply(peer,quick,spells)
    local p=remote(peer)
    if not p or not inventory_helper.has_complete_inventory(p.entity) then return false end
    local ok,complete=pcall(inventory_helper.set_item_data,{quick,spells},p,false,true)
    if not ok or not complete then return false end
    if alive(p.entity) then util.set_ent_firing_blocked(p.entity,true) end
    p.latest_inventory=quick -- legacy remote respawn cache, never local
    return true
end
function M.normal_received(peer,packet)
    if not ready() or not remote(peer) or type(packet)~="table" then return false end
    if not M.valid_snapshot(packet[1],packet[2],true) then return false end
    local s=state(peer,remote(peer))
    if packet[2]==nil then
        -- A legacy quick-only message is not a full inventory recovery.
        -- Do not overwrite the latest full replica; request an owner snapshot.
        require_repair(s)
        return false
    end
    -- A normal owner snapshot invalidates any older outstanding response,
    -- successful or not: an older response must never roll it back.
    require_repair(s)
    s.pending=nil
    if apply(peer,packet[1],packet[2]) then
        accepted(s,false)
        return true
    end
    return false
end
function M.request_peer(peer)
    if not ready() then return false end
    local p=remote(peer)
    if not p then return false end
    local s=state(peer,p)
    -- Cannot bypass backoff by repeated UI clicks or every current-slot packet.
    require_repair(s)
    return true
end
function M.missing_slot(peer,slot)
    if not ready() or not remote(peer) or type(slot)~="table" then return false end
    local s=state(peer,remote(peer))
    local key=tostring(slot[1])..":"..tostring(slot[2])..":"..tostring(slot[3])
    if s.missing_key~=key then s.missing_key=key;s.missing_attempts=0;s.missing_until=0 end
    if frame()<(s.missing_until or 0) then return false end
    if (s.missing_attempts or 0)>=max_attempts then
        s.missing_attempts=0;s.missing_until=frame()+cooldown
        return false
    end
    if frame()-s.last<retry_interval and not s.need then return false end
    require_repair(s)
    return true
end
function M.slot_ok(peer)
    local s=peers[peer]
    if s then s.missing_key=nil;s.missing_attempts=0;s.missing_until=0 end
end
function M.request_all()
    local n=0
    for peer in pairs(ctx.players or {}) do if M.request_peer(peer) then n=n+1 end end
    return n
end
function M.announce()
    if not ready() or frame()<next_announce then return false end
    local q,f=snapshot()
    if not q then return false end
    next_announce=frame()+120
    net.send_player_inventory(q,f)
    return true
end
function M.reset()
    peers,inbox,served={},{},{}
    seq,next_request,next_response,next_announce=0,0,0,0
    incarnation=tostring({}):gsub("table: ","")
end
function M.tick()
    if not ready() then return end
    local now=frame()
    for peer in pairs(peers) do
        if not remote(peer) then peers[peer]=nil end
    end
    for peer in pairs(served) do if not remote(peer) then served[peer]=nil end end
    -- Only one full owner response every 30 frames, bounded pending queue.
    for peer,r in pairs(inbox) do
        if now>r.deadline or not remote(peer) then inbox[peer]=nil
        elseif now>=next_response then
            local q,f=snapshot()
            next_response=now+30
            if q then
                inbox[peer]=nil
                local history=served[peer] or {tokens={},order={}}
                served[peer]=history
                history.tokens[r.token]=true;history.order[#history.order+1]=r.token
                if #history.order>4 then history.tokens[table.remove(history.order,1)]=nil end
                -- The token belongs to one requester. Never send a complete
                -- recovery snapshot to unrelated guests, even on route failure.
                net.send_to_peer(peer,response_key,{peer,r.token,epoch(),q,f},true)
            end
            break
        end
    end
    if now<next_request then return end
    -- Round-robin by least recent attempt; at most one network request per
    -- 60 frames across the whole lobby. A good normal packet avoids requests.
    local candidate,best
    for peer,p in pairs(ctx.players or {}) do
        if remote(peer) then
            local s=state(peer,p)
            if s.pending and now>=s.next then s.pending=nil end
            if audit_due(peer,s,now) then s.need=true;s.routine=true end
            if s.need and not s.pending and now>=s.next and inventory_helper.has_complete_inventory(p.entity) then
                if s.attempts>=max_attempts then s.attempts=0;s.next=now+cooldown
                elseif not best or (best.routine and not s.routine)
                    or (s.routine==best.routine and (s.last_attempt or -1)<(best.last_attempt or -1)) then
                    candidate,best=peer,s
                end
            end
        end
    end
    if candidate then
        seq=seq+1
        local token=incarnation..":"..tostring(seq)
        -- Both request and reply are ordered. Avoid invalidating an
        -- otherwise good answer on a busy hop just to ask for it again.
        best.pending=token;best.attempts=best.attempts+1;best.last_attempt=now
        best.next=now+(best.routine and audit_timeout or retry_interval)
        if best.missing_key then best.missing_attempts=(best.missing_attempts or 0)+1 end
        next_request=now+60
        net.send_to_peer(candidate,request_key,{candidate,token,epoch()},true)
    end
end
net.net_handling.mod[request_key]=function(peer,msg)
    if not ready() or not valid_peer(peer) or peer==ctx.my_id or not remote(peer)
        or type(msg)~="table" or msg[1]~=ctx.my_id or msg[3]~=epoch() or not valid_token(msg[2]) then return end
    if served[peer] and served[peer].tokens[msg[2]] then return end
    local old=inbox[peer]
    if old and old.token==msg[2] then return end
    local count=0;for _ in pairs(inbox) do count=count+1 end
    if old or count<max_inbox then inbox[peer]={token=msg[2],deadline=frame()+retry_interval} end
end
net.net_handling.mod[response_key]=function(peer,msg)
    if not ready() or not remote(peer) or type(msg)~="table" or msg[1]~=ctx.my_id or msg[3]~=epoch() then return end
    local s=state(peer,remote(peer))
    if not s.pending or s.pending~=msg[2] or frame()>=s.next then return end
    if not M.valid_snapshot(msg[4],msg[5],false) then return end
    local routine=s.routine
    require_repair(s)
    s.pending=nil
    if apply(peer,msg[4],msg[5]) then accepted(s,routine) end
end
return M
