-- Version visibility only: never disconnect anybody, and no numeric RPC slots.
local M={}
local version="5.4.4"
ctx.foxy_version=version
local key="foxy.ew.version.v1"
local peers={}
local connected_at={}
local warned={}
local next_hello=0
local function active() return ctx.ready and not ctx.run_ended and ctx.my_id~=nil end
local function announce() net.send(key, version, true) end
local function player_name(peer)
    local p=ctx.players and ctx.players[peer]
    return p and p.name or tostring(peer)
end
local function warn(peer, other)
    local signature=other or "unconfirmed"
    if warned[peer]==signature then return end
    warned[peer]=signature
    local label=player_name(peer)
    print("Foxy Noita Co-op v"..version.." mismatch: "..label.." ("..signature..")")
    GamePrintImportant("Разные версии Foxy Noita Co-op",label..": "..(other and ("v"..other) or "не подтвердил версию")..". Замените всю папку quant.ew у всех.")
end
net.net_handling.mod[key]=function(peer, value)
    if not active() or type(peer)~="string" or peer==ctx.my_id or type(value)~="string" or #value>20
        or not value:match("^%d+%.%d+[%d%.]*$") then return end
    local previous=peers[peer]
    peers[peer]=value
    if value==version then
        if previous~=version then print("Foxy Noita Co-op v"..version.." peer verified: "..player_name(peer)) end
        warned[peer]=nil
    else warn(peer,value) end
end
-- A player starting the next game may have missed our periodic message
-- while still looking at Game Over. Never wait 300 frames for the next one.
function M.on_peer_welcome(peer)
    if active() and peer~=ctx.my_id then net.send_to_peer(peer,key,version,true) end
end
function M.on_peer_leave(peer)
    peers[peer],connected_at[peer],warned[peer]=nil,nil,nil
end
function M.on_world_initialized()
    print("Noita EW | Foxy Noita Co-op v"..version.." active")
end
function M.on_world_update()
    if not active() then return end
    local now=GameGetFrameNum()
    if now>=next_hello then announce(); next_hello=now+300 end
    for peer,p in pairs(ctx.players or {}) do
        if peer~=ctx.my_id then
            if p.dc then M.on_peer_leave(peer)
            else
                if connected_at[peer]==nil then connected_at[peer]=now end
                if peers[peer]~=nil and peers[peer]~=version then warn(peer,peers[peer])
                elseif peers[peer]==nil and now-connected_at[peer]>=900 then warn(peer,nil) end
            end
        end
    end
end
return M
