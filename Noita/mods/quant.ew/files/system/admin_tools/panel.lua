-- Host-only view. All commands (including actions on the host) still go
-- through the owner, token, replay, cooldown and terrain checks.
local M = {}
local opened, page, confirm = false, 1
local targets = {}
local GOLD, ACTIVE, ALERT = {1,.82,.39}, {.57,1,.75}, {1,.58,.49}
local INFO, MUTED, NORMAL = {.66,.87,1}, {.7,.7,.74}, {.96,.94,.87}

local ru = {
    host="Инструменты хоста", roster="Игроки", ready="на связи", idle="Пока нет игроков",
    waiting="Ждём ответ...", connecting="Ожидаем связь", dead="Дух", confirm="Ещё раз!",
    teleport="Телепорт", camera="Камера", resync="Синхр.", again="Нажмите ещё раз",
    tip="Выберите цель справа от имени. Подтвердите действие вторым нажатием.",
    choose="Следующий игрок для телепорта", help_camera="Вернуть игроку управление камерой",
    help_resync="Запросить у владельца актуальный инвентарь", help_teleport="Переместить рядом с выбранным игроком",
    done="Выполнено", rate="Слишком часто. Подождите", expired="Команда устарела",
    recovering="Игрок восстанавливает связь. Действие отменено",
    unconfirmed="Ответ не получен. Проверьте состояние игрока", failed="Действие сейчас небезопасно или недоступно",
    recover="Дождитесь ответа. Повторно отправлять команду не нужно.",
}
local en = {
    host="Host tools", roster="Players", ready="online", idle="Waiting for players",
    waiting="Awaiting reply...", connecting="Awaiting connection", dead="Spirit", confirm="Confirm!",
    teleport="Teleport", camera="Camera", resync="Resync", again="Press again",
    tip="Choose the destination beside the name. Press an action twice to confirm.",
    choose="Next teleport destination", help_camera="Return control of the camera to the player",
    help_resync="Request the owner's current inventory", help_teleport="Move beside the selected player",
    done="Completed", rate="Too soon. Please wait", expired="Command expired",
    recovering="Player reconnecting. Action cancelled",
    unconfirmed="No reply. Check the player before retrying", failed="Unsafe or unavailable",
    recover="Waiting for a reply. No need to send the same command again.",
}

local function color(gui,c)
    GuiColorSetForNextWidget(gui,c[1],c[2],c[3],1)
end

local function hovered(gui)
    local _,_,hot=GuiGetPreviousWidgetInfo(gui)
    return hot
end

function M.cancel() confirm=nil end
function M.reset()
    opened,page,targets,confirm=false,1,{},nil
end
function M.forget(id)
    targets[id]=nil
    for actor,dest in pairs(targets) do if dest==id then targets[actor]=nil end end
    if confirm and (confirm.peer==id or confirm.dst==id) then M.cancel() end
end

local function roster(ready,now,living)
    local rows, online = {}, 0
    for id,p in pairs(ctx.players) do
        if not p.dc then
            local a=ready[id]
            local valid=a and now>=a.frame and now-a.frame<=360
            local active=valid and a.alive and living(p)
            if valid then online=online+1 end
            rows[#rows+1]={id=id,name=p.name or id,token=valid and a.token or nil,alive=active,player=p}
        end
    end
    -- Stable rows during a brief outage. Never retarget by list index.
    table.sort(rows,function(a,b)
        if a.id==ctx.my_id then return b.id~=ctx.my_id end
        if b.id==ctx.my_id then return false end
        return tostring(a.id)<tostring(b.id)
    end)
    return rows,online
end

local function destination(row,rows)
    local first, selected
    for _,other in ipairs(rows) do
        if other.alive and other.id~=row.id then
            first=first or other
            if selected then return selected,other end
            if other.id==targets[row.id] then selected=other end
        end
    end
    if not first then return end
    if not selected then
        targets[row.id]=first.id
        return destination(row,rows)
    end
    return selected,first
end

local function health(p)
    local status=p.status or {}
    local hp,max=status.hp,status.max_hp
    if p==ctx.my_player or not hp or not max then
        local c=EntityGetFirstComponentIncludingDisabled(p.entity,"DamageModelComponent")
        if not c or c==0 then return end
        hp,max=ComponentGetValue2(c,"hp"),ComponentGetValue2(c,"max_hp")
    end
    if type(hp)~="number" or type(max)~="number" or hp~=hp or not (max>0) then return end
    return math.max(0,math.min(100,math.floor(100*hp/max+.5)))
end

function M.draw(gui,ready,pending,living,notice,send)
    local s=GameTextGetTranslatedOrNot("$current_language")=="русский" and ru or en
    local hud=ctx.hud
    if opened then color(gui,GOLD) end
    if hud.button(gui,889001,8,7,s.host) then opened=not opened; M.cancel() end
    if not opened then return end
    local now=GameGetFrameNum()
    if confirm and confirm.until_frame<now then M.cancel() end
    local rows,online=roster(ready,now,living)
    local pages=math.max(1,math.ceil(#rows/4))
    page=math.min(page,pages)
    local x,y=10,52
    local w=math.min(GuiGetScreenDimensions(gui)-x-9,342)
    local first,last=(page-1)*4+1,math.min(page*4,#rows)
    local footer=y+15+math.max(1,last-first+1)*14
    hud.panel(gui,889003,x,y,w,footer-y+12)
    if pages>1 and hud.button(gui,889002,x,y, "< "..page.."/"..pages.." >") then
        page=page%pages+1
        M.cancel()
        return
    end
    color(gui,GOLD)
    GuiText(gui,x+(pages>1 and 58 or 0),y,s.roster.."   "..online.."/"..#rows.." "..s.ready)
    local hint,tint=s.tip,INFO
    local recent=notice and notice.until_frame>=now
    if recent then
        local actor=ctx.players[notice.peer]
        local who=hud.name(gui,actor and actor.name or notice.peer,64)
        local reason=notice.ok and s.done or (notice.reason=="rate" and s.rate)
            or (notice.reason=="recovering" and s.recovering)
            or (notice.reason=="expired" and s.expired) or (notice.reason=="unconfirmed" and s.unconfirmed) or s.failed
        hint,tint=who.."  /  "..(s[notice.op] or "").."  /  "..reason,notice.ok and ACTIVE or ALERT
    end
    if #rows==0 then GuiText(gui,x,y+15,s.idle) end
    local prompt
    for i=first,last do
        local r=rows[i]
        local ry,bid=y+15+(i-1)%4*14,889100+((i-1)%4)*10
        color(gui,r.id==ctx.my_id and GOLD or r.token and NORMAL or MUTED)
        GuiText(gui,x,ry,hud.name(gui,r.name,54))
        if hovered(gui) then hint,tint=hud.name(gui,r.name,240).."  /  "..tostring(r.id),INFO end
        if r.alive then
            local hp=health(r.player)
            if hp then
                color(gui,hp<30 and ALERT or ACTIVE)
                GuiText(gui,x+57,ry,hp.."%")
            end
        elseif r.token then
            color(gui,MUTED)
            GuiText(gui,x+57,ry,s.dead)
        end
        if pending[r.id] then
            color(gui,GOLD)
            GuiText(gui,x+87,ry,s.waiting)
            hint,tint=s.recover,GOLD
        elseif not r.token then
            color(gui,MUTED)
            GuiText(gui,x+87,ry,s.connecting)
        else
            local dest,next_dest
            if r.alive then dest,next_dest=destination(r,rows) end
            if dest then
                color(gui,INFO)
                local text="> "..hud.name(gui,dest.name,67)
                if dest==next_dest then GuiText(gui,x+86,ry,text)
                else
                    if hud.button(gui,bid,x+86,ry,text) then targets[r.id]=next_dest.id;M.cancel() end
                    if hovered(gui) then hint,tint=s.choose,INFO end
                end
            end
            local function button(op,bx,id,to)
                local dst,token=to and to.id,to and to.token
                local armed=confirm and confirm.peer==r.id and confirm.token==r.token and confirm.op==op
                    and confirm.dst==dst and confirm.destination_token==token
                color(gui,armed and GOLD or NORMAL)
                if hud.button(gui,id,bx,ry,armed and s.confirm or s[op]) then
                    if armed then
                        M.cancel()
                        send(r.id,op,dst,r.token,token)
                    else
                        confirm={peer=r.id,token=r.token,op=op,dst=dst,destination_token=token,until_frame=now+180}
                    end
                end
                if hovered(gui) and not (recent and notice.op==op and notice.peer==r.id) then
                    hint,tint=s["help_"..op],INFO
                end
                if confirm and confirm.peer==r.id and confirm.op==op and confirm.token==r.token
                    and confirm.dst==dst and confirm.destination_token==token then
                    prompt=s.again.."  /  "..s[op].."  /  "..hud.name(gui,r.name,72)
                    if to then prompt=prompt.." > "..hud.name(gui,to.name,72) end
                end
            end
            if dest then button("teleport",x+170,bid+1,dest) end
            button("camera",x+232,bid+2)
            if r.alive then button("resync",x+292,bid+3) end
        end
    end
    if confirm and not prompt then M.cancel() end
    color(gui,prompt and GOLD or tint)
    GuiText(gui,x,footer,hud.line(gui,prompt or hint,w))
end

return M
