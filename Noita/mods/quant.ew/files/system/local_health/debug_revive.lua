-- Host-only rescue commands are bound to a specific death episode, not to
-- a player's name/entity ID (either can change while a request is in flight).
local M={}
local function waiting(ctx,net)
    return not ctx.host_id or ctx.host_id==0 or ctx.ready==false
        or net.connect_failed or net.connection_lost or ctx.recovery_guard_active
        or (ctx.proxy_opt and ctx.proxy_opt.foxy_recovering)
end
local function clock()
    if GameGetRealWorldTimeSinceStarted then
        local t=GameGetRealWorldTimeSinceStarted()
        if type(t)=="number" and t>=0 and t<math.huge then return t end
    end
    return GameGetFrameNum()/60
end
function M.new(read_time)
    local state={offers={},sequence=0,now=read_time or clock}
    function state:receive(sender,host,target,me,token,current,allowed,stamp)
        if not host or host==0 or sender~=host or target~=me or not allowed
            or type(token)~="string" or token=="" or token~=current then return false end
        if self.queued or self.finished==token then return false end
        local request={token=token,host=host,stamp=stamp}
        -- Only this owner issues and dates offers. Never compare the two
        -- machines' clocks. Consume the offer even if the body later changes.
        for i,offer in ipairs(self.offers) do
            if offer.stamp==stamp and offer.token==token and offer.host==host then
                request.issued=offer.time
                table.remove(self.offers,i)
                break
            end
        end
        self.queued=request
        return true
    end
    function state:run(current,allowed,restore,ctx,net)
        local request=self.queued
        if not request then return nil end
        if ctx then
            if request.host~=ctx.host_id then self.queued=nil;return nil end
            -- A reliable command can arrive before the proxy confirms the
            -- run. Keep it inert until confirmation, then revalidate it.
            if waiting(ctx,net) then return nil end
            if net.rpc_report and ctx.my_id~=request.host then
                local issued=request.issued
                local now=self.now()
                allowed=allowed and issued and now>=issued and now-issued<=10
            end
        end
        self.queued=nil
        local token=request.token
        if allowed and token==current and self.finished~=token then
            local ok,result=pcall(restore)
            if ok and result==true then self.finished=token;return token,true,request.stamp end
        end
        return token,false,request.stamp
    end
    -- Only a host needs the death token. Send the command to the owner
    -- alone and return its outcome only to the same host. Local host
    -- commands use the same validated handler through net.rpc_to.
    function state:send(net,peer,fn,...)
        if not peer then return false end
        if net.rpc_to then return net.rpc_to(peer,fn,...) end
        -- Compatibility with the original EW API. A failed directed
        -- send on the current API must never fall back to a broadcast.
        fn(...)
        return true
    end
    function state:forget()
        self.sent,self.host,self.at=nil,nil,nil
    end
    function state:leave()
        self:forget()
        self.offers,self.queued={},nil
    end
    function state:announce(ctx,net,fn,episode,now)
        if ctx.is_host or ctx.host_id==ctx.my_id or waiting(ctx,net) then
            self:forget()
            return false
        end
        if self.host==ctx.host_id and self.sent==episode and self.at and now>=self.at
            and (episode=="" or now-self.at<120) then return false end
        if net.rpc_report then
            if episode=="" then
                self.offers={}
                if not net.rpc_report(fn,episode) then return false end
            else
                self.sequence=math.max(now,self.sequence+1)
                local stamp=self.sequence
                if not net.rpc_report(fn,episode,stamp) then return false end
                -- Retain the previous offer across a brief outage, but never
                -- authorize a command solely because the death ID still fits.
                if #self.offers>=8 then table.remove(self.offers,1) end
                self.offers[#self.offers+1]={token=episode,host=ctx.host_id,stamp=stamp,time=self.now()}
            end
        elseif net.rpc_to then
            return false
        else
            fn(episode)
        end
        self.host,self.sent,self.at=ctx.host_id,episode,now
        return true
    end
    return state
end
return M
