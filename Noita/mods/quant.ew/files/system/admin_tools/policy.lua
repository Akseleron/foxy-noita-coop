-- Stateless validation and a per-target replay-resistant command gate.
local M={}
function M.finite(n) return type(n)=="number" and n==n and math.abs(n)<100000000 end
function M.valid_nonce(n) return type(n)=="number" and n>=1 and n<=2147483647 and n%1==0 end
function M.allowed(op) return op=="camera" or op=="resync" or op=="teleport" end
-- Both numbers are from the intended recipient's game, so this check
-- does not compare peers' clocks, start times or frame rates.
function M.recent(sample,now)
    return M.finite(sample) and sample%1==0 and sample>=0 and sample<=now and now-sample<=360
end
function M.new()
    local state={token=nil,last_nonce=0,last_at={}}
    function state:receive(sender,host,target,me,token,own_token,nonce,op,valid,frame)
        if sender==nil or sender~=host or target~=me or type(token)~="string" or #token>96
            or token=="" or token~=own_token or not M.allowed(op) or not M.valid_nonce(nonce)
            or not valid or not M.finite(frame) then return false,"invalid" end
        if self.token~=token then self.token=token;self.last_nonce=0;self.last_at={} end
        if nonce<=self.last_nonce then return false,"stale" end
        self.last_nonce=nonce -- consume even rate-limited command; never replay later
        local prev=self.last_at[op]
        if prev and frame-prev<180 then return false,"rate" end
        self.last_at[op]=frame
        return true
    end
    return state
end
-- Noita wraps the biome map every width*512 pixels, centered at x=0.
function M.world(x,width)
    if not M.finite(x) or not M.finite(width) or width<=0 then return nil end
    return math.floor((x+width/2)/width)
end
function M.same_world(x,y,width)
    local a,b=M.world(x,width),M.world(y,width)
    return a~=nil and a==b
end
return M
