-- Host-only presentation. A row is never proof of ownership. The target
-- must still confirm the host, episode, form and single-use offer locally.
local M={}
local text={
    alive={"Жив","Alive"},heart={"Сердце на земле","Heart on ground"},
    held={"Сердце несут","Carried heart"},ghost={"Призрак","Ghost"},
    returning={"Возвращается","Returning"},missing={"Тело пропало","Body missing"},
    escrow={"Архив вещей","Saved inventory"},fallback={"Только тело","Body only"},
    conflict={"Статус не совпал","Status mismatch"},
    terrain={"Сердце ждёт загрузки земли","Heart waiting for terrain"},
    unknown={"Нет данных","No report"}, offline={"Нет связи","Offline"},
    pending={"Ждём ответ","Awaiting reply"},expired={"Нужно свежее подтверждение","Request expired"},
    recovering={"Восстанавливается связь","Reconnecting"},changed={"Состояние изменилось","State changed"},
    proof={"Нет подтверждения удаления вещей","Item retirement not proven"},
    archive={"Нет целой копии тела","No intact body snapshot"},
    wallet={"Баланс не подтверждён","Wallet unverified"},
    duplicate={"Найдена ещё одна копия вещи","Another item copy exists"},
    released={"Вещь уже выдана в мир","Item was released into the world"},
    foreign={"Другой владелец вещи","Different item owner"},
    mismatch={"Состояние вещи изменилось","Item state changed"},
    invalid={"Не удалось собрать инвентарь","Invalid inventory"},
    native={"Не удалось вернуть тело","Body restore failed"},
    uncertain={"Возврат не подтверждён","Uncertain ownership"},
    failed={"Возврат не выполнен","Restore failed"},
    timeout={"Нет ответа. Проверьте игрока","No reply. Check player"},
    ok={"Игрок возвращён","Player restored"},
    after={"После возврата","After restore"},
    post_body={"Тело пропало","Body missing"},
    post_parent={"Тело в инвентаре","Body attached to inventory"},
    post_input={"Управление отключено","Controls disabled"},
    post_gui={"Инвентарь скрыт","Inventory UI missing"},
    authority={"Возврат запрещён","Recovery not allowed"},
    rescue={"Вернуть","Restore"},yes={"Подтвердить","Confirm"},
    warn_items={"Только тело, без вещей и золота","Emergency body, no items/gold"},
    warn_gold={"Вернуть без золота","Certified inventory, no gold"},
    confirm_items={"Да, без вещей и золота","Confirm NO items/gold"},
    confirm_gold={"Да, без золота","Confirm NO gold"},
    title={"Воскрешение","Rescue"}, hint={"Выберите игрока и подтвердите возврат","Choose a player and confirm recovery"},
}
local locked={terrain=true,conflict=true,missing=true,offline=true,unknown=true,proof=true,archive=true,uncertain=true,
    released=true,foreign=true,native=true,mismatch=true,recovering=true}
local function color(gui,r,g,b)
    if GuiColorSetForNextWidget then GuiColorSetForNextWidget(gui,r,g,b,1) end
end
function M.new()
    local panel={page=1}
    function panel:cancel(peer)
        if not peer or (self.confirm and self.confirm.peer==peer) then self.confirm=nil end
    end
    function panel:notice(peer,reason,now)
        self.last={peer=peer,reason=reason,expires=now+7}
    end
    function panel:begin(gui,ctx)
        GuiStartFrame(gui)
        local _,h=GuiGetScreenDimensions(gui)
        local click=ctx.hud and ctx.hud.button or GuiButton
        if click(gui,879100,8,h-43,text.title[GameTextGetTranslatedOrNot("$current_language")=="русский" and 1 or 2]) then
            self.open=not self.open
            self:cancel()
        end
    end
    function panel:draw(gui,ctx,rows,now,send)
        local lang=GameTextGetTranslatedOrNot("$current_language")=="русский" and 1 or 2
        local function tr(key) return (text[key] or text.failed)[lang] end
        local hud=ctx.hud or {}
        local click=hud.button or GuiButton
        local function fit(value,w) return hud.line and hud.line(gui,value,w) or tostring(value) end
        local width,h=GuiGetScreenDimensions(gui)
        local w=math.min(382,width-18)
        if not self.open then return end
        if self.confirm and now>=self.confirm.expires then self:cancel() end
        -- Keep each row anchored from the bottom, preserving the original
        -- hot area for a single casualty. Never bind a click to a row index.
        local cap=math.max(1,math.min(8,math.floor((h-111)/16)))
        local pages=math.max(1,math.ceil(#rows/cap))
        self.page=math.min(self.page,pages)
        local first=(self.page-1)*cap+1
        local count=math.min(cap,#rows-first+1)
        local top=h-63-count*16
        if hud.panel then hud.panel(gui,879090,8,top,w,count*16+11) end
        local offset=0
        if pages>1 then
            if click(gui,879091,8,top,"< "..self.page.."/"..pages.." >") then
                self.page=self.page%pages+1; self:cancel(); return
            end
            offset=54
        end
        local notice=self.last
        if notice and now<notice.expires and ctx.players[notice.peer] then
            color(gui,1,.82,.4)
            GuiText(gui,8+offset,top,fit(tr(notice.reason).."  /  "..tostring(ctx.players[notice.peer].name or notice.peer),w-offset))
        else
            color(gui,.71,.85,1)
            GuiText(gui,8+offset,top,fit(tr("hint"),w-offset))
        end
        for i=1,count do
            local row=rows[first+i-1]
            local y=h-63-(i-1)*16
            local c=self.confirm
            local same=c and c.peer==row.peer
            local confirm=same and c.token==row.token and c.form==row.form and c.reason==row.reason
            local enabled=row.token~="" and not row.pending and not locked[row.form] and not locked[row.reason]
            if same and (not enabled or not confirm) then self:cancel() end
            local name=hud.name and hud.name(gui,row.name,74) or row.name
            local status=tr(row.form)
            if row.pending then status=tr("pending")
            elseif row.reason then status=status.." / "..tr(row.reason) end
            local split=math.min(174,math.floor(w*.49))
            if enabled then
                local label=confirm and "yes" or "rescue"
                if row.form=="escrow" then label=confirm and "confirm_gold" or "warn_gold"
                elseif row.form=="fallback" then label=confirm and "confirm_items" or "warn_items" end
                if confirm or row.form=="fallback" or row.form=="escrow" then color(gui,1,.79,.32) end
                if click(gui,879100+i,8,y,fit(tr(label).."  "..name,split-5)) then
                    if confirm then
                        self:cancel()
                        send(row)
                    else
                        self.confirm={peer=row.peer,token=row.token,form=row.form,reason=row.reason,expires=now+6}
                    end
                end
            else
                GuiText(gui,8,y,name)
            end
            if row.reason then color(gui,1,.64,.49)
            elseif row.form=="alive" then color(gui,.6,1,.7)
            else color(gui,.73,.87,1) end
            GuiText(gui,8+split,y,fit(status,w-split))
        end
    end
    return panel
end
return M
