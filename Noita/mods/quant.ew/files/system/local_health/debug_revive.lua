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
M.waiting=waiting
-- Observe the owner after a confirmed switch. An alarm is information only:
-- it must never mint another death token, inventory copy or rescue command.
local function body_issue(e)
    if not e or e==0 or not EntityGetIsAlive(e) then return "post_body" end
    if EntityGetRootEntity(e)~=e then return "post_parent" end
    if not EntityHasTag(e,"player_unit") then return "post_body" end
    local controls=EntityGetFirstComponentIncludingDisabled(e,"ControlsComponent")
    if not controls or controls==0 or not ComponentGetIsEnabled(controls)
        or not ComponentGetValue2(controls,"enabled") then return "post_input" end
    for _,gui in ipairs(EntityGetComponentIncludingDisabled(e,"InventoryGuiComponent") or {}) do
        if ComponentGetIsEnabled(gui) and not ComponentHasTag(gui,"ew_foxy_spectator_gui") then return nil end
    end
    return "post_gui"
end
function M.new(read_time)
    local state={offers={},sequence=0,now=read_time or clock}
    function state:follow(e,frame)
        self.watch={entity=e,due=frame+6,deadline=frame+360}
    end
    function state:postcheck(ctx,net,frame,dead)
        local w=self.watch
        if not w then return end
        local p=ctx.my_player
        local e=p and p.entity
        -- Normal death and legitimate changes of form own their own UI.
        if dead or ctx.run_ended or (p and p.currently_polymorphed)
            or (e and e~=0 and e~=w.entity and EntityGetIsAlive(e)) then
            self.watch=nil
            return
        end
        if frame<w.due then return w.issue end
        if frame>w.deadline and not w.issue then self.watch=nil;return end
        w.due=frame+6
        if waiting(ctx,net) or ctx.is_inventory_open or ctx.is_texting then
            w.previous=nil
            return w.issue
        end
        local issue=body_issue(e)
        if not issue then
            w.issue=nil
        elseif issue==w.previous and issue~=w.issue then
            w.issue=issue
            print("EW revive follow-up: "..issue)
        end
        if w.issue then w.due=frame+30 end
        w.previous=issue
        return w.issue
    end
    function state:receive(sender,host,target,me,token,current,allowed,stamp,form)
        if not host or host==0 or sender~=host or target~=me or not allowed
            or type(token)~="string" or token=="" or token~=current then return false end
        if self.queued or self.finished==token then return false end
        local request={token=token,host=host,stamp=stamp,form=form}
        -- Only this owner issues and dates offers. Never compare the two
        -- machines' clocks. Consume the offer even if the body later changes.
        for i,offer in ipairs(self.offers) do
            if offer.stamp==stamp and offer.token==token and offer.host==host and offer.form==form then
                request.issued=offer.time
                table.remove(self.offers,i)
                break
            end
        end
        self.queued=request
        return true
    end
    function state:run(current,allowed,restore,ctx,net,form)
        local request=self.queued
        if not request then return nil end
        local reason="changed"
        if ctx then
            if request.host~=ctx.host_id then self.queued=nil;return nil end
            -- A reliable command can arrive before the proxy confirms the
            -- run. Keep it inert until confirmation, then revalidate it.
            if waiting(ctx,net) then return nil end
            if net.rpc_report and ctx.my_id~=request.host then
                local issued=request.issued
                local now=self.now()
                if not issued or now<issued or now-issued>10 then allowed=false;reason="expired" end
            end
        end
        self.queued=nil
        local token=request.token
        if allowed and token==current and self.finished~=token and request.form==form then
            local ok,result,why=pcall(restore)
            if ok and result==true then self.finished=token;return token,true,request.stamp end
            reason=ok and why or "failed"
            -- A failed request has consumed its offer. Issue a new one before
            -- asking the host for a second confirmation, never replay it.
            self:forget()
        end
        return token,false,request.stamp,reason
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
        self.sent,self.host,self.at,self.form,self.time=nil,nil,nil,nil,nil
    end
    function state:leave()
        self:forget()
        self.offers,self.queued={},nil
    end
    function state:announce(ctx,net,fn,episode,now,form,reason,scope)
        if ctx.is_host or ctx.host_id==ctx.my_id or waiting(ctx,net) then
            self:forget()
            return false
        end
        if self.host==ctx.host_id and self.sent==episode and self.at and now>=self.at
            and self.form==form and self.reason==reason
            and ((episode=="" and (not scope or (now-self.at<240 and self.now()-self.time<4)))
                or (episode~="" and now-self.at<120 and self.now()-self.time<2)) then return false end
        if self.host and (self.host~=ctx.host_id or self.sent~=episode or self.form~=form) then
            self.offers={}
        end
        if net.rpc_report then
            local run=scope and scope()
            if scope and not run then return false end
            if episode=="" then
                self.offers={}
                if run then
                    self.sequence=math.max(now,self.sequence+1)
                    if not net.rpc_report(fn,episode,self.sequence,form,reason,run) then return false end
                elseif reason then
                    if not net.rpc_report(fn,episode,0,"alive",reason) then return false end
                elseif not net.rpc_report(fn,episode) then return false end
            else
                self.sequence=math.max(now,self.sequence+1)
                local stamp=self.sequence
                if run then
                    if not net.rpc_report(fn,episode,stamp,form,reason,run) then return false end
                elseif not net.rpc_report(fn,episode,stamp,form,reason) then return false end
                -- Retain the previous offer across a brief outage, but never
                -- authorize a command solely because the death ID still fits.
                if #self.offers>=8 then table.remove(self.offers,1) end
                self.offers[#self.offers+1]={token=episode,host=ctx.host_id,stamp=stamp,time=self.now(),form=form}
            end
        elseif net.rpc_to then
            return false
        else
            fn(episode)
        end
        self.host,self.sent,self.at=ctx.host_id,episode,now
        self.form,self.reason,self.time=form,reason,self.now()
        return true
    end
    return state
end
return M
