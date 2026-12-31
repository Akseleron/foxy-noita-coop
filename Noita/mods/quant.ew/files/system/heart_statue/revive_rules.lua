-- Alternate mode: explicit throw toward an anchor only, not a biome-wide trigger.
-- Holy Mountain altar anchors remain; world anchors have one charge for the team.
local M = {}
local stock = dofile_once("mods/quant.ew/files/system/heart_statue/heart_stock.lua")
local overlay = dofile_once("mods/quant.ew/files/system/heart_statue/marker_overlay.lua")
local spot_message = "foxy.ew.revive.spot.v1"
local spent_message = "foxy.ew.revive.spent.v1"
local radius = 36
local marker_offset = 9 -- same vertical offset as marker_overlay.draw
local bucket_size = 64
local scope = ""
local prefix = "ew_foxy_revive_"
local inbox = prefix .. "pickup_queue_v2"
local query_msg = "foxy.ew.revive.nearby.request.v2"
local reply_msg = "foxy.ew.revive.nearby.reply.v2"
local last_query = {}
local hp_message="foxy.ew.hp.orb.v1"
local function remember_stock(x,y,kind)
    if (not stock.files[kind] and kind~=8 and kind~=9) or type(x)~="number" or type(y)~="number" or x~=x or y~=y
        or math.abs(x)>=1000000 or math.abs(y)>=1000000 then return false end
    x,y=math.floor(x+0.5),math.floor(y+0.5)
    local prefix="ew_foxy_hp_source_near_"..scope..math.floor(x/256).."_"..math.floor(y/256)
    local entry=x..","..y..","..kind..";"
    local old=GlobalsGetValue(prefix,"")
    if #old<1800 and not (";"..old):find(";"..entry,1,true) then
        GlobalsSetValue(prefix,old..entry)
        return true
    end
    return false
end
-- Discovery alone is not a pickup. Advertise the real source without
-- creating a charge, even if somebody explores far ahead of their team.
local discovered={}
function M.discover(x,y,kind)
    if stock.files[kind] and remember_stock(x,y,kind) then
        discovered[#discovered+1]={x,y,kind}
    end
end

local function nearby_sources(x,y,visit)
    for bx=math.floor((x-256)/256),math.floor((x+256)/256) do
        for by=math.floor((y-256)/256),math.floor((y+256)/256) do
            local key="ew_foxy_hp_source_near_"..scope..bx.."_"..by
            for sx,sy,kind in GlobalsGetValue(key,""):gmatch("(%-?%d+),(%-?%d+),([1-589]);") do
                visit(tonumber(sx),tonumber(sy),tonumber(kind))
            end
        end
    end
end
local scan_x,scan_y,scan_frame
local query_x, query_y, query_frame
local altar_kind = 6
local orb_kind = 7
local files = stock.kind
local thrown, cache = nil, {}
local request_msg = "foxy.ew.revive.charge.request.v3"
local grant_msg = "foxy.ew.revive.charge.grant.v3"
local finish_msg = "foxy.ew.revive.charge.finish.v3"
local receipt_msg = "foxy.ew.revive.charge.receipt.v5"
local ledger = dofile_once("mods/quant.ew/files/system/heart_statue/charge_ledger.lua")
if net.map_messages then
    net.map_messages(spot_message, hp_message, spent_message, query_msg, reply_msg,
        request_msg, grant_msg, finish_msg, receipt_msg)
end
local next_settlement = 0
local reported_unknown = false

local function to_host(key, data)
    if net.send_to_host then return net.send_to_host(key, data, true) end
    return net.send(key, data, true)
end

local function to_peer(peer, key, data)
    if net.send_to_peer then return net.send_to_peer(peer, key, data, true) end
    return net.send(key, data, true)
end
local sequence_key = prefix .. "charge_sequence_v3"

local function active()
    return ctx.proxy_opt.no_notplayer and not ctx.proxy_opt.pvp and not ctx.run_ended
end

local function personal_hp()
    return active() or (ctx.proxy_opt.game_mode=="local_health" and not ctx.proxy_opt.pvp and not ctx.run_ended)
end

local function valid_coords(x, y)
    return type(x) == "number" and type(y) == "number" and x == x and y == y
        and math.abs(x) < 1000000 and math.abs(y) < 1000000
end

local function reusable(x,y,kind)
    -- Only the actual spawn_hp stand, registered by altar_minus16 / altar_zero.
    -- An ordinary heart elsewhere in the same biome remains a finite marker.
    return kind == altar_kind
end

local navigation = dofile_once("mods/quant.ew/files/system/heart_statue/point_navigation.lua")
local next_scan,last_px,last_py,last_point,last_k=0
local bx_index, index_loaded = {}, false
local index_key = prefix .. "nav_buckets_v1"

local function note_bucket(id)
    if not index_loaded then
        index_loaded = true
        for token in GlobalsGetValue(index_key,""):gmatch("[^;]+") do
            if token:match("^%-?%d+_%-?%d+$") then bx_index[token]=true end
        end
    end
    if not bx_index[id] then
        bx_index[id]=true
        local old=GlobalsGetValue(index_key,"")
        if #old<24000 then GlobalsSetValue(index_key,old..id..";") end
    end
end

local function key(x, y, kind)
    return kind .. "_" .. math.floor(x + 0.5) .. "_" .. math.floor(y + 0.5)
end

local function load_bucket(bx, by)
    local id = bx .. "_" .. by
    if not cache[id] then
        local points = {}
        for sx, sy, kind in GlobalsGetValue(prefix .. "bucket_" .. id, ""):gmatch("(%-?%d+),(%-?%d+),(%d);") do
            local x, y, k = tonumber(sx), tonumber(sy), tonumber(kind)
            points[key(x, y, k)] = { x, y, k }
        end
        cache[id] = points
        if next(points) then note_bucket(id) end
    end
    return cache[id], id
end

-- A personal heal can arrive before the stand packet or be restored from an
-- older save. Its sprite may be offset, even across a bucket boundary. Keep
-- the pickup itself, but never offer its extra charge next to the real stand.
local function altar_sprite(x,y,kind)
    -- The final temple heal also overlaps a real stand. Its biome is
    -- boss_arena, and a remote scene can be missing its biome data.
    -- Kind 5 alone never establishes a stand; look up the actual kind 6.
    if kind == altar_kind or kind == orb_kind
        or (kind ~= 5 and BiomeMapGetName(x,y) ~= "$biome_holymountain") then
        return false
    end
    for bx=math.floor((x-18)/bucket_size),math.floor((x+18)/bucket_size) do
        for by=math.floor((y-18)/bucket_size),math.floor((y+18)/bucket_size) do
            for _, point in pairs(load_bucket(bx,by)) do
                if point[3] == altar_kind and (point[1]-x)^2+(point[2]-y)^2 <= 18^2 then
                    return true
                end
            end
        end
    end
    return false
end

local function nearby_points(x,y,kind,visit)
    for bx=math.floor((x-8)/bucket_size),math.floor((x+8)/bucket_size) do
        for by=math.floor((y-8)/bucket_size),math.floor((y+8)/bucket_size) do
            for pk,p in pairs(load_bucket(bx,by)) do
                local d=(p[1]-x)^2+(p[2]-y)^2
                if p[3]==kind and d<=8^2 then
                    if not visit then return true end
                    visit(pk,d)
                end
            end
        end
    end
end

function M.remember(x, y, kind)
    if not valid_coords(x, y) or type(kind) ~= "number" or kind % 1 ~= 0 or kind < 1 or kind > 7 then
        return false
    end
    x, y = math.floor(x + 0.5), math.floor(y + 0.5)
    if altar_sprite(x,y,kind) then return false end
    -- Use the same tolerance as the host's finite charge ledger. A bobbing
    -- heart at a bucket edge cannot leave two pluses on consecutive pickups.
    if stock.files[kind] and nearby_points(x,y,kind) then return false end
    local points, id = load_bucket(math.floor(x / bucket_size), math.floor(y / bucket_size))
    local k = key(x, y, kind)
    if not points[k] then
        local gkey = prefix .. "bucket_" .. id
        local existing = GlobalsGetValue(gkey, "")
        if #existing >= 2048 then return false end
        GlobalsSetValue(gkey, existing .. x .. "," .. y .. "," .. kind .. ";")
        points[k] = { x, y, kind }
        note_bucket(id)
        next_scan=0 -- new finite pickup or late arrival of an actual stand
        return true
    end
    return false
end

-- A personal second pickup must not create another finite charge even
-- when the orb has moved a few pixels. The host chooses one location.
function M.announce_orb(x,y)
    if ctx.is_host and active() and M.remember(x,y,orb_kind) then
        net.send(spot_message,{x,y,orb_kind},true)
    end
end

local function used(k)
    return GameHasFlagRun(prefix .. "spent_" .. k)
end

local function mark_used(k)
    GameAddFlagRun(prefix .. "spent_" .. k)
end

local delayed_pickups
local function consume_pickups()
    -- Retain the engine-backed pickup queue through an outage. A retry or
    -- a duplicate reliable delivery cannot create a second source/charge.
    local delayed=not ctx.is_host and ctx.proxy_opt.foxy_recovering
    if not delayed then
        delayed_pickups=nil
        for _=1,math.min(6,#discovered) do
            net.send(hp_message,table.remove(discovered),true)
        end
    end
    local pending = GlobalsGetValue(inbox, "")
    if pending == "" then return end
    if delayed then
        if active() and pending~=delayed_pickups then
            delayed_pickups=pending
            for sx,sy,k in pending:gmatch("(%-?%d+),(%-?%d+),([1-7]);") do
                M.remember(tonumber(sx),tonumber(sy),tonumber(k))
            end
        end
        return
    end
    for sx, sy, k in pending:gmatch("(%-?%d+),(%-?%d+),([1-9]);") do
        local x, y, kind = tonumber(sx), tonumber(sy), tonumber(k)
        if not active() then
            if stock.files[kind] then
                remember_stock(x,y,kind)
                net.send(hp_message,{x,y,kind},true)
            end
            goto continue
        elseif kind==8 or kind==9 then
            if remember_stock(x,y,kind) then net.send(hp_message,{x,y,kind},true) end
            goto continue
        end
        local new = M.remember(x, y, kind)
        if stock.files[kind] then remember_stock(x,y,kind) end
        -- Report a real pickup even if the same charge existed from the other peer.
        if new or stock.files[kind] or kind==altar_kind then
            net.send(spot_message, {x, y, kind}, true)
        end
        ::continue::
    end
    GlobalsSetValue(inbox, "")
end

net.net_handling.mod[spot_message] = function(peer, data)
    if not active() or not ctx.ready or type(data) ~= "table" then return end
    local p = ctx.players[peer]
    -- A reliable pickup can arrive before that peer's unreliable movement update.
    if p and not p.dc then
        M.remember(data[1], data[2], data[3])
        if stock.files[data[3]] then remember_stock(data[1],data[2],data[3]) end
        stock.know(data[1],data[2],data[3])
    end
end

net.net_handling.mod[hp_message]=function(peer,data)
    if personal_hp() and ctx.ready and ctx.players[peer] and not ctx.players[peer].dc and type(data)=="table"
        and (stock.files[data[3]] or data[3]==8 or data[3]==9) then
        remember_stock(data[1],data[2],data[3])
        stock.know(data[1],data[2],data[3])
    end
end

net.net_handling.mod[query_msg] = function(peer, data)
    if not personal_hp() or not ctx.ready or not ctx.is_host or type(data) ~= "table"
        or not ctx.players[peer] or ctx.players[peer].dc then return end
    local x, y = data[1], data[2]
    if not valid_coords(x,y) then return end
    local now = GameGetFrameNum()
    if last_query[peer] and now-last_query[peer] < 60 then return end
    last_query[peer] = now
    local points = {}
    if active() then
        for bx = math.floor((x-256)/bucket_size), math.floor((x+256)/bucket_size) do
            for by = math.floor((y-192)/bucket_size), math.floor((y+192)/bucket_size) do
                for k, p in pairs(load_bucket(bx,by)) do
                    if #points==128 then
                        to_peer(peer,reply_msg,{peer,points,{}})
                        points={}
                    end
                    points[#points+1] = {p[1],p[2],p[3],used(k)}
                end
            end
        end
    end
    local rewards={}
    nearby_sources(x,y,function(sx,sy,kind)
        if #rewards==32 then
            to_peer(peer,reply_msg,{peer,points,rewards})
            points,rewards={},{}
        end
        rewards[#rewards+1]={sx,sy,kind}
    end)
    if #points > 0 or #rewards>0 then to_peer(peer,reply_msg,{peer,points,rewards}) end
end

net.net_handling.mod[reply_msg] = function(peer, data)
    if not personal_hp() or not ctx.ready or ctx.is_host or peer ~= ctx.host_id or type(data) ~= "table"
        or data[1] ~= ctx.my_id or type(data[2]) ~= "table" or #data[2] > 128 then return end
    if type(data[3])=="table" and #data[3]<=32 then
        for _, reward in ipairs(data[3]) do
            if type(reward)=="table" and (stock.files[reward[3]] or reward[3]==8 or reward[3]==9) then
                remember_stock(reward[1],reward[2],reward[3])
                stock.know(reward[1],reward[2],reward[3])
            end
        end
    end
    if not active() then return end
    for _, spot in ipairs(data[2]) do
        if type(spot) == "table" then
            M.remember(spot[1],spot[2],spot[3])
            if spot[4] == true and valid_coords(spot[1],spot[2]) and type(spot[3]) == "number"
                and spot[3] % 1 == 0 and spot[3] >= 1 and spot[3] <= 7 then
                mark_used(key(spot[1],spot[2],spot[3]))
            end
        end
    end
end

local function parse_key(k)
    if type(k) ~= "string" or #k >= 32 then return end
    local kind,x,y=k:match("^([1-7])_(%-?%d+)_(%-?%d+)$")
    kind,x,y=tonumber(kind),tonumber(x),tonumber(y)
    if kind and valid_coords(x,y) then return x,y,kind end
end

local function valid_nonce(n)
    return type(n)=="number" and n==math.floor(n) and n>=0 and n<2147483648
end

local function nearby_aliases(k,visit)
    local x,y,kind=parse_key(k)
    if x then nearby_points(x,y,kind,visit) end
end

local function host_key(k)
    if not parse_key(k) then return end
    local best,bestd=k,math.huge
    nearby_aliases(k,function(pk,d)
        local score=d+(used(pk) and -1000 or ledger.held(pk) and -500 or 0)
        if score<bestd or score==bestd and pk<best then best,bestd=pk,score end
    end)
    return best
end

local function mark_aliases(k)
    if not parse_key(k) then return end
    mark_used(k)
    nearby_aliases(k,function(pk) mark_used(pk) end)
end

net.net_handling.mod[spent_message] = function(peer, k)
    if active() and peer==ctx.host_id and parse_key(k) then mark_aliases(k) end
end

local function same_anchor(a, b)
    local ax,ay,ak=parse_key(a)
    local bx,by,bk=parse_key(b)
    return ax and bx and ak==bk and (ax-bx)^2+(ay-by)^2<=8^2
end

local function receive_grant(data)
    local t=thrown
    if type(data)~="table" or data[1]~=ctx.my_id or not valid_nonce(data[3]) or not parse_key(data[2]) then return end
    if t and t.pending and t.pending.nonce==data[3] and same_anchor(data[2],t.pending.k) then
        if data[4]=="granted" then
            t.pending.granted=data[2]
        elseif data[4]=="used" then
            mark_aliases(data[2]); mark_aliases(t.pending.k)
            ledger.clear(data[3])
            thrown=nil
        elseif data[4]=="busy" then
            t.pending.retry=GameGetFrameNum()+30
        elseif data[4]=="invalid" then
            ledger.clear(data[3])
            thrown=nil
        end
    end
end

net.net_handling.mod[grant_msg] = function(peer,data)
    if active() and peer==ctx.host_id then receive_grant(data) end
end

local function reply(peer,k,n,result)
    local data={peer,k,n,result}
    if peer==ctx.my_id then receive_grant(data) else to_peer(peer,grant_msg,data) end
end

local function host_request(peer,data)
    if not active() or not ctx.is_host or not ctx.ready or type(data)~="table"
        or not valid_nonce(data[2]) or not ctx.players[peer] or ctx.players[peer].dc then return end
    local k=host_key(data[1])
    if not k then return end
    local n=data[2]
    local x,y,kind=parse_key(k)
    if reusable(x,y,kind) or altar_sprite(x,y,kind) then reply(peer,k,n,"invalid"); return end
    if used(k) then reply(peer,k,n,"used"); return end
    M.remember(x,y,kind)
    reply(peer,k,n,ledger.claim(peer,k,n))
end
net.net_handling.mod[request_msg]=host_request

local function receive_receipt(peer,data)
    if not active() or peer~=ctx.host_id or type(data)~="table" or data[1]~=ctx.my_id
        or not valid_nonce(data[3]) or not parse_key(data[2]) then return end
    local p=ledger.pending()
    if not p or p.nonce~=data[3] or not same_anchor(p.k,data[2]) then return end
    if data[4]=="spent" and (p.phase=="spent" or p.phase=="cancel") then
        mark_aliases(data[2]);mark_aliases(p.k)
    elseif data[4]~="cancel" or p.phase~="cancel" then
        return
    end
    ledger.clear(p.nonce)
end
net.net_handling.mod[receipt_msg]=receive_receipt

local function host_finish(peer,data)
    if not active() or not ctx.is_host or type(data)~="table" or not valid_nonce(data[2])
        or not parse_key(data[1]) or type(data[3])~="boolean" or not peer then return end
    local k,phase,first=ledger.settle(peer,data[1],data[2],data[3],same_anchor,mark_aliases)
    if not k then return end
    if first and phase=="spent" then net.send(spent_message,k,true) end
    local receipt={peer,k,data[2],phase}
    if peer==ctx.my_id then receive_receipt(peer,receipt) else to_peer(peer,receipt_msg,receipt) end
end
net.net_handling.mod[finish_msg]=host_finish

local function request(p)
    local data={p.k,p.nonce}
    p.retry=GameGetFrameNum()+90
    if ctx.is_host then host_request(ctx.my_id,data) else to_host(request_msg,data) end
end

local function send_finish(k,n,commit)
    local data={k,n,commit}
    next_settlement=GameGetFrameNum()+120
    if ctx.is_host then host_finish(ctx.my_id,data) else to_host(finish_msg,data) end
end

local function finish(p,commit)
    local k=p.granted or p.k
    ledger.journal(k,p.nonce,commit and "spent" or "cancel")
    if ctx.is_host or not ctx.proxy_opt.foxy_recovering then send_finish(k,p.nonce,commit) end
end

-- Called for living as well as dead owners. A successful restore removes
-- the heart, so retrying only while a heart exists would strand its receipt.
function M.settle_pending()
    if not active() or not ctx.ready or not ctx.my_id then return end
    local p=ledger.pending()
    if not p then return end
    if p.phase=="asking" then
        if thrown and thrown.pending and thrown.pending.nonce==p.nonce then return end
        -- A module restart before entering the callback proves no effect.
        p.phase="cancel"
        ledger.journal(p.k,p.nonce,p.phase)
    end
    if p.phase~="spent" and p.phase~="cancel" then
        if not reported_unknown then
            reported_unknown=true
            print("EW revive: outcome unverified, keeping the finite charge reserved")
            if GamePrint and GameTextGetTranslatedOrNot then
                local ru=GameTextGetTranslatedOrNot("$current_language")=="русский"
                GamePrint(ru and "EW: результат воскрешения неизвестен. Заряд точки зарезервирован."
                    or "EW: revival outcome unknown. The charge remains reserved.")
            end
        end
        return
    end
    if not ctx.is_host and ctx.proxy_opt.foxy_recovering then
        next_settlement=0
        return
    end
    if GameGetFrameNum()>=next_settlement then send_finish(p.k,p.nonce,p.phase=="spent") end
end

local function cancel()
    local t=thrown
    thrown=nil
    if t and t.pending then finish(t.pending,false) end
end

function M.is_pending(item)
    return thrown~=nil and thrown.entity==item
end

-- The first 240 frames after a throw are a collision sweep. Only a
-- confirmed contact may defer a ghost while waiting for the host.
function M.awaiting_revival(item)
    return M.is_pending(item) and thrown.contact~=nil
end

function M.arm(item, ox, oy, confirmed_carrier)
    if not active() or not ctx.my_player or item ~= ctx.my_player.entity or not EntityHasTag(item, "heart_statue") then
        return
    end
    -- Only a verified, already executed carrier throw can arrive from the
    -- replayed reliable prefix. New local interactions still stay disabled.
    if not ctx.is_host and ctx.proxy_opt.foxy_recovering and not confirmed_carrier then return end
    local x, y = EntityGetTransform(item)
    if valid_coords(ox, oy) and (x == nil or (x-ox)^2 + (y-oy)^2 <= 128^2) then
        x, y = ox, oy
    end
    if thrown then cancel() end
    local now=GameGetFrameNum()
    thrown = { entity = item, detach_deadline=now+45, until_frame=now+240, x = x, y = y }
end

function M.disarm(item)
    if thrown and thrown.entity == item then cancel() end
end

local function grounded(item)
    local parent = EntityGetParent(item)
    return parent == nil or parent == 0 or EntityGetRootEntity(item)==item
end

local function dist_to_segment(px, py, x0, y0, x1, y1)
    local a, b = x1 - x0, y1 - y0
    local d = a * a + b * b
    local f = d > 0 and math.max(0, math.min(1, ((px - x0) * a + (py - y0) * b) / d)) or 0
    local tx, ty = x0 + f*a, y0 + f*b
    return (px-tx)^2+(py-ty)^2,tx,ty
end

local function target(x0, y0, x, y)
    local best, bestd, best_reusable
    local function consider(px, py, kind)
        if not kind or not valid_coords(px, py) then return end
        local k = key(px, py, kind)
        local again = reusable(px,py,kind)
        if not again and (used(k) or altar_sprite(px,py,kind)) then return end
        local d, tx, ty = dist_to_segment(px, py, x0, y0, x, y)
        local md,mtx,mty=dist_to_segment(px,py-marker_offset,x0,y0,x,y)
        if md<d then d,tx,ty=md,mtx,mty end
        -- Aim at the visible marker, not into the supporting floor.
        if d <= radius^2 and (not RaytracePlatforms(tx,ty,px,py-marker_offset)
            or not RaytracePlatforms(tx,ty,px,py-3) or not RaytracePlatforms(tx,ty,px,py-14))
            and (bestd == nil or d < bestd or (d == bestd and k < best)) then
            best, bestd, best_reusable = k, d, again
        end
    end
    local dx,dy=x-x0,y-y0
    local search=math.sqrt(dx*dx+dy*dy)/2+radius
    for _, ent in ipairs(EntityGetInRadiusWithTag(x0+dx/2,y0+dy/2,search,"drillable") or {}) do
        if EntityGetIsAlive(ent) and grounded(ent) and not EntityHasTag(ent,"ew_foxy_orb_no_charge") then
            local kind=files[EntityGetFilename(ent)]
            if kind then
                local px,py,origin_kind=stock.anchor(ent)
                if not px then px,py=EntityGetTransform(ent) end
                consider(px,py,origin_kind or kind)
            end
        end
    end
    for bx = math.floor((math.min(x0,x)-radius)/bucket_size), math.floor((math.max(x0,x)+radius)/bucket_size) do
        -- Buckets index the stand, but its visible plus can be one row
        -- above it. Include that row of anchors in the candidate search.
        -- consider() still enforces the exact radius and line of sight.
        for by = math.floor((math.min(y0,y)-radius)/bucket_size), math.floor((math.max(y0,y)+radius+marker_offset)/bucket_size) do
            for _, spot in pairs(load_bucket(bx, by)) do
                consider(spot[1], spot[2], spot[3])
            end
        end
    end
    return best, best_reusable
end

function M.tick(item, revive)
    local t=thrown
    if not t then return end
    if not active() or t.entity~=item or not EntityGetIsAlive(item) then cancel();return end
    local now=GameGetFrameNum()
    if not grounded(item) then
        if t.ground_seen or now>t.detach_deadline then cancel() end
        return
    end
    t.ground_seen=true
    local recovering=not ctx.is_host and ctx.proxy_opt.foxy_recovering
    -- Stop the response timeout only after a real hit. Never extend the
    -- physics sweep or use the straight line across an unobserved trajectory.
    if t.paused then
        if recovering then return end
        t.until_frame=t.until_frame+math.max(0,now-t.paused)
        t.paused=nil
    end
    if now>t.until_frame then cancel();return end
    if t.pending and recovering then t.paused=now;return end
    local x,y=EntityGetTransform(item)
    if not valid_coords(x,y) then return end
    if t.pending then
        local p=t.pending
        if p.granted then
            thrown=nil
            ledger.journal(p.granted,p.nonce,"applying")
            local ok,restored=pcall(revive,p.hit_x,p.hit_y)
            if ok and restored then
                mark_aliases(p.granted);mark_aliases(p.k)
                finish(p,true)
            elseif ok and restored==false then
                print("EW revive: restore declined, releasing finite charge")
                finish(p,false)
            else
                print("EW revive: restore interrupted: "..tostring(restored))
                M.settle_pending()
            end
        elseif used(p.k) then cancel()
        elseif now>=p.retry then request(p) end
        return
    end
    if not t.contact then
        local x0,y0=t.x,t.y
        t.x,t.y=x,y
        if not valid_coords(x0,y0) or math.abs(x-x0)>128 or math.abs(y-y0)>128 then x0,y0=x,y end
        local k,again=target(x0,y0,x,y)
        if not k then return end
        local px,py=parse_key(k)
        if not px then return end
        local _,hit_x,hit_y=dist_to_segment(px,py-marker_offset,x0,y0,x,y)
        t.contact={k=k,again=again,x=hit_x,y=hit_y}
    end
    local contact=t.contact
    local k,again,hit_x,hit_y=contact.k,contact.again,contact.x,contact.y
    if not again and used(k) then cancel();return end
    if recovering then
        t.paused=now
        print("EW revive: holding confirmed contact until proxy recovery")
        return
    end
    if again then
        thrown=nil
        local ok,restored=pcall(revive,hit_x,hit_y)
        if not ok or not restored then print("EW revive: reusable restore failed: "..tostring(restored)) end
        return
    end
    if ledger.pending() then return end
    local sequence=((tonumber(GlobalsGetValue(sequence_key,"0")) or 0)+1)%2147483648
    GlobalsSetValue(sequence_key,tostring(sequence))
    t.pending={k=k,nonce=sequence,hit_x=hit_x,hit_y=hit_y}
    ledger.journal(k,sequence,"asking")
    request(t.pending)
end

local function each_finite(x,y,visit)
    if not active() or not ctx.ready or not valid_coords(x,y) then return end
    if not index_loaded then
        index_loaded=true
        for token in GlobalsGetValue(index_key,""):gmatch("[^;]+") do
            if token:match("^%-?%d+_%-?%d+$") then bx_index[token]=true end
        end
    end
    local pw=check_parallel_pos(x)
    for bucket in pairs(bx_index) do
        local bx,by=bucket:match("^(%-?%d+)_(%-?%d+)$")
        for k,point in pairs(load_bucket(tonumber(bx),tonumber(by))) do
            if not used(k) and not reusable(point[1],point[2],point[3])
                and not altar_sprite(point[1],point[2],point[3])
                and pw==check_parallel_pos(point[1]) then visit(point,k) end
        end
    end
end

function M.map_points(x,y)
    local points={}
    each_finite(x,y,function(point)points[#points+1]=point end)
    return points
end

-- A pickup marks a route even before someone dies. Keep just the nearest
-- available finite target at the edge, with the full selection on the map.
local function route(x,y,now)
    if ModSettingGet("quant.ew.disable_arrows") or GameHasFlagRun("ending_game_completed") then
        last_point,last_k=nil,nil
        next_scan=0
        return
    end
    if next_scan==0 or (last_k and used(last_k)) or not last_px
        or check_parallel_pos(last_px)~=check_parallel_pos(x)
        or (now>=next_scan and (x-last_px)^2+(y-last_py)^2>=12^2) then
        local best
        last_point,last_k,last_px,last_py=nil,nil,x,y
        each_finite(x,y,function(point,k)
            local d=(point[1]-x)^2+(point[2]-y)^2
            if not best or d<best or (d==best and k<last_k) then
                best,last_point,last_k=d,point,k
            end
        end)
        next_scan=now+12
    end
    if last_point then navigation.draw_edge_plus(last_point) end
end

function M.enter_map(tag)
    if scope == tag then return end
    scope = tag
    prefix = "ew_foxy_revive_" .. tag
    inbox = prefix .. "pickup_queue_v2"
    index_key = prefix .. "nav_buckets_v1"
    sequence_key = prefix .. "charge_sequence_v3"
    last_query, cache, bx_index = {}, {}, {}
    discovered, scan_x, scan_y, scan_frame = {}, nil, nil, nil
    delayed_pickups=nil
    thrown, query_x, query_y, query_frame = nil, nil, nil, nil
    index_loaded, reported_unknown = false, false
    next_scan, next_settlement = 0, 0
    last_px, last_py, last_point, last_k = nil, nil, nil, nil
    ledger.enter_map(tag)
    stock.enter_map(tag)
end

-- Older worlds missed boss_arena.spawn_hp. Only repair a saved temple
-- heal when the original scene still corroborates it. A biome name, an
-- arbitrary heart, or the workshop alone cannot create a reusable point.
local function restore_source(x,y,kind)
    stock.know(x,y,kind)
    if kind~=5 or not active() or nearby_points(x,y,altar_kind)
        or BiomeMapGetName(x,y)~="$biome_boss_arena"
        or not DoesWorldExistAt(x-1,y-1,x+17,y+1) then return end
    for _,e in ipairs(EntityGetInRadiusWithTag(x+16,y,2,"coop_respawn") or {}) do
        if EntityGetIsAlive(e) and EntityGetRootEntity(e)==e
            and EntityGetFilename(e)=="data/entities/buildings/coop_respawn.xml" then
            -- Use the ordinary reliable queue, also during a disconnect.
            local enqueue=dofile_once("mods/quant.ew/files/system/heart_statue/revive_queue.lua")
            enqueue(x,y,altar_kind)
            return
        end
    end
end

function M.draw_spots()
    if not personal_hp() or not ctx.ready then return end
    if active() then M.settle_pending() end
    consume_pickups()
    local x, y = GameGetCameraPos()
    if not valid_coords(x, y) then return end
    local now = GameGetFrameNum()
    -- A saved source can outlive a chunk, its original sprite and the Lua
    -- table. Reload only nearby buckets, including on the host after rejoin.
    if not scan_frame or now-scan_frame>=90 or math.abs(x-scan_x)>=120 or math.abs(y-scan_y)>=120 then
        scan_x,scan_y,scan_frame=x,y,now
        nearby_sources(x,y,restore_source)
    end
    stock.fill(x,y)
    if ctx.proxy_opt.foxy_recovering then
        -- Invalidate the whole sample. A stationary camera needs a new
        -- host snapshot too, even if its previous coordinates still match.
        query_x, query_y, query_frame = nil, nil, nil
    elseif not ctx.is_host and ctx.host_id and (not query_frame or now-query_frame >= 180)
        and (not query_x or math.abs(x-query_x) >= 140 or math.abs(y-query_y) >= 112
            or now-query_frame >= 600) then
        query_x, query_y, query_frame = x,y,now
        to_host(query_msg,{x,y})
    end
    if not active() or navigation.map_open() then return end
    local half_x,half_y = overlay.begin(x,y)
    if not half_x then return end
    for bx = math.floor((x-half_x)/bucket_size), math.floor((x+half_x)/bucket_size) do
        for by = math.floor((y-half_y)/bucket_size), math.floor((y+half_y)/bucket_size) do
            for k, spot in pairs(load_bucket(bx, by)) do
                local again = reusable(spot[1],spot[2],spot[3])
                if again or (not used(k) and not altar_sprite(spot[1],spot[2],spot[3])) then
                    overlay.draw(spot[1],spot[2],again)
                end
            end
        end
    end
    route(x,y,now)
end

return M
