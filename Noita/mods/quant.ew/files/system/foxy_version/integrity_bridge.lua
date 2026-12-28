-- Only the local trusted proxy channel supplies observed preflight results.
-- A remote Lua peer cannot spoof this handler by sending an ordinary mod RPC.
ctx.foxy_integrity_peers = {}
net.net_handling.proxy.foxy_integrity = function(_, peer, status)
    if type(peer) ~= "string" or #peer ~= 16 or not peer:match("^%x+$") then return end
    if status == "offline" then ctx.foxy_integrity_peers[peer] = nil; return end
    if status ~= "verified" and status ~= "mismatch" and status ~= "unverified" then return end
    ctx.foxy_integrity_peers[peer] = {status=status, version=status=="verified" and "5.4.0" or nil}
end
return {}
