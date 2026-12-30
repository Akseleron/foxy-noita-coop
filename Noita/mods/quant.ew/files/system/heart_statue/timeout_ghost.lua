-- The statue's owner is the only machine allowed to initiate this transition.
-- The ghost uses the exact wands from the character at the moment of death.
-- Keep the original serialized player intact; copies are non-loot until the ghost dies.
local M={timeout=90*60,tag="ew_foxy_timeout_ghost",wand_tag="ew_foxy_ghost_wand"}
local heart_tag="heart_statue"
local ghost_path="mods/quant.ew/files/system/local_health/notplayer/notplayer.xml"
local wand_script="mods/quant.ew/files/system/heart_statue/ghost_wand_cleanup.lua"

-- Express the monotonic real-world clock in nominal frame units so the
-- existing timer logic still uses 90*60; low simulation FPS cannot stretch it.
local last_real, last_frame, clock
function M.now()
    local frame = GameGetFrameNum and GameGetFrameNum() or 0
    local real
    if GameGetRealWorldTimeSinceStarted then
        local ok,seconds=pcall(GameGetRealWorldTimeSinceStarted)
        if ok and type(seconds)=="number" and seconds>=0 and seconds<math.huge then
            real=seconds*60
        end
    end
    -- A temporary API failure must not mix an absolute process time with
    -- a run-local frame counter and age a new heart by the whole session.
    if not clock then
        clock = real or frame
    elseif real and last_real and real >= last_real then
        clock = clock + (real-last_real)
    else
        clock = clock + math.max(0,frame-last_frame)
    end
    last_real, last_frame = real, frame
    return clock
end

function M.resume(frame,item,elapsed)
    elapsed=tonumber(elapsed) or 0
    if elapsed~=elapsed or elapsed<0 or elapsed>M.timeout then elapsed=0 end
    return {item=item,since=frame-elapsed}
end

function M.step(state,frame,item,eligible,held,pending)
    if not eligible or held then return nil,false end
    if not state or state.item~=item or frame<state.since then
        state={item=item,since=frame}
    end
    -- Keep an active throw's resurrection opportunity ahead of the timer.
    if pending then state.since=frame end
    return state,frame-state.since>=M.timeout
end

local function alive(e) return e and e~=0 and EntityGetIsAlive(e) end
function M.is_ghost(e) return alive(e) and EntityHasTag(e,M.tag) end
function M.is_unheld_heart(e)
    return alive(e) and EntityHasTag(e,heart_tag) and EntityGetRootEntity(e)==e
end

local function tags(e)
    EntityAddTag(e,"ew_notplayer")
    EntityAddTag(e,"polymorphed")
    EntityAddTag(e,"polymorphed_player")
end

-- Snapshot exact quick-inventory wands before the initial character is serialized.
-- Store each entity recursively through the same native serializer as original EW.
local stock_key="ew_foxy_ghost_wands_v2"
local function base64_lib()
    return dofile_once("mods/quant.ew/files/resource/base64.lua")
end
local function read_wands(player)
    local codec=base64_lib()
    local out={"v2"}
    local _,max_hp,has_hp=util.get_ent_health(player)
    local cap=util.get_ent_health_cap(player)
    if has_hp and type(max_hp)=="number" and max_hp>0 and max_hp==max_hp then
        out[#out+1]="hp:"..tostring(max_hp)..","..tostring(cap or 0)
    end
    local inv=EntityGetFirstComponentIncludingDisabled(player,"Inventory2Component")
    local selected=inv and ComponentGetValue2(inv,"mActiveItem") or 0
    if inv and (not selected or selected==0) then selected=ComponentGetValue2(inv,"mActualActiveItem") or 0 end
    local quick=inventory_helper.get_inventory_items({entity=player},"inventory_quick") or {}
    local seen=false
    for _,item in ipairs(quick) do if item==selected then seen=true;break end end
    if not seen and alive(selected) and EntityGetRootEntity(selected)==player then quick[#quick+1]=selected end
    for _,item in ipairs(quick) do
        local ability=EntityGetFirstComponentIncludingDisabled(item,"AbilityComponent")
        local ic=EntityGetFirstComponentIncludingDisabled(item,"ItemComponent")
        if ability and ic and ComponentGetValue2(ability,"use_gun_script") then
            local sx,sy=ComponentGetValue2(ic,"inventory_slot")
            sx,sy=tonumber(sx) or 0,tonumber(sy) or 0
            out[#out+1]=string.format("%d,%d,%d:%s",sx,sy,selected==item and 1 or 0,codec.encode(util.serialize_entity(item)))
        end
    end
    return table.concat(out,"\n")
end
function M.capture(player)
    GlobalsSetValue(stock_key,"")  -- never reuse a prior death's inventory
    local ok,encoded=pcall(read_wands,player)
    if ok then GlobalsSetValue(stock_key,encoded);return true end
    print("EW timed ghost: snapshot failed: "..tostring(encoded))
    return false
end

-- For an already dead player whose heart predates this version, obtain the
-- wand list from the original player snapshot. The scratch entity is never
-- registered as a player and every copied child is killed before returning.
local function destroy_scratch(e)
    if not alive(e) then return end
    for _,child in ipairs(EntityGetAllChildren(e) or {}) do destroy_scratch(child) end
    for _,c in ipairs(EntityGetComponentIncludingDisabled(e,"LuaComponent") or {}) do
        ComponentSetValue2(c,"execute_on_removed",false)
        EntitySetComponentIsEnabled(e,c,false)
    end
    local pick=EntityGetFirstComponentIncludingDisabled(e,"ItemPickUpperComponent")
    if pick then ComponentSetValue2(pick,"drop_items_on_death",false) end
    local parent=EntityGetParent(e)
    if parent and parent~=0 then EntityRemoveFromParent(e) end
    EntityKill(e)
end
local function stock(x,y)
    local saved=GlobalsGetValue(stock_key,"")
    if saved:sub(1,2)=="v2" then return saved end
    local original=GlobalsGetValue("ew_local_player_dead","")
    assert(original~="","missing original character")
    local source
    local ok,result=pcall(function()
        source=util.deserialize_entity(base64_lib().decode(original),x,y)
        assert(alive(source),"failed to decode original character")
        return read_wands(source)
    end)
    if alive(source) then destroy_scratch(source) end
    if not ok then error(result) end
    GlobalsSetValue(stock_key,result)
    return result
end

local function strip_stock(e)
    -- A temporary ghost copy is not the personal stock transaction owner.
    -- Retain the genuine source's run flags and remove copy-only origin metadata.
    for _,v in ipairs(EntityGetComponentIncludingDisabled(e,"VariableStorageComponent") or {}) do
        if ComponentHasTag(v,"ew_foxy_stock_identity_v3") or ComponentGetValue2(v,"name")=="foxy_ew_personal_identity_v3" then
            EntityRemoveComponent(e,v)
        end
    end
    for _,tag in ipairs({"ew_foxy_stock_identity_v3","ew_foxy_personal_item","ew_foxy_owned_stock_v3","ew_foxy_preserve_exclusion"}) do
        if EntityHasTag(e,tag) then EntityRemoveTag(e,tag) end
    end
    for _,child in ipairs(EntityGetAllChildren(e) or {}) do if alive(child) then strip_stock(child) end end
end

local function mark_copy(wand, is_wand)
    strip_stock(wand)
    EntityAddTag(wand,M.wand_tag)
    EntityAddTag(wand,"ew_no_enemy_sync")
    for _,v in ipairs(EntityGetComponentIncludingDisabled(wand,"VariableStorageComponent") or {}) do
        if ComponentGetValue2(v,"name")=="ew_gid_lid" then EntityRemoveComponent(wand,v) end
    end
    for _,lua in ipairs(EntityGetComponentIncludingDisabled(wand,"LuaComponent") or {}) do
        if ComponentHasTag(lua,"ew_des_lua") or ComponentHasTag(lua,"ew_remove_on_send") then EntityRemoveComponent(wand,lua) end
    end
    if ewext and ewext.notrack then ewext.notrack(wand) end
    local ic=EntityGetFirstComponentIncludingDisabled(wand,"ItemComponent")
    if ic then
        ComponentSetValue2(ic,"is_pickable",false)
        -- On a card the same field means Always Cast. The cleanup component
        -- and the frozen, non-pickable inventory already protect every copy.
        if is_wand then ComponentSetValue2(ic,"permanently_attached",true) end
        ComponentSetValue2(ic,"is_frozen",true)
    end
    EntityAddComponent2(wand,"LuaComponent",{
        _tags="enabled_in_world,enabled_in_inventory,enabled_in_hand",
        execute_every_n_frame=1, script_source_file=wand_script,
        script_throw_item=wand_script,
    })
end

function M.make_ghost(heart)
    if not M.is_unheld_heart(heart) then return nil end
    local x,y=EntityGetTransform(heart)
    if x==nil or y==nil then return nil end
    local new=EntityLoad(ghost_path,x,y)
    if not alive(new) then return nil end
    local copies={}
    local ok,err=pcall(function()
        tags(new)
        EntityAddTag(new,M.tag)
        EntitySetName(new,ctx.my_id.."?")
        local codec=base64_lib()
        local selected,first
        local data=stock(x,y)
        -- Save & Quit can turn the v2 LF separators into CRLF. Normalize
        -- the local copy only. Never trim or rewrite the base64 payloads.
        if data:find("\r",1,true) then
            data=data:gsub("\r\n","\n")
            assert(not data:find("\r",1,true),"invalid death inventory line break")
        end
        local count=0
        for line in data:gmatch("[^\n]+") do
            if line:sub(1,3)=="hp:" then
                local mh,cap=line:match("^hp:([^,]+),([^,]+)$")
                mh,cap=tonumber(mh),tonumber(cap)
                if mh and mh>0 and mh==mh then util.set_ent_health(new,{mh,mh}) end
                if cap and cap==cap then util.set_ent_health_cap(new,cap) end
            elseif line~="v2" then
                local sx,sy,active,encoded=line:match("^(%-?%d+),(%-?%d+),([01]):(.+)$")
                assert(encoded,"invalid death inventory entry")
                local wand=util.deserialize_entity(codec.decode(encoded),x,y)
                copies[#copies+1]=wand
                assert(alive(wand),"death wand copy failed to load")
                local ability=EntityGetFirstComponentIncludingDisabled(wand,"AbilityComponent")
                assert(ability and ComponentGetValue2(ability,"use_gun_script"),"death inventory is not a wand")
                -- Retain original spells, capacity, stats, shuffle and appearance.
                -- Reset native cast timers just like inventory_helper.deserialize_single_item.
                ComponentSetValue2(ability,"mNextFrameUsable",0)
                ComponentSetValue2(ability,"mCastDelayStartFrame",0)
                ComponentSetValue2(ability,"mReloadNextFrameUsable",0)
                assert(inventory_helper.store_wand(new,wand),"ghost inventory missing")
                assert(EntityGetRootEntity(wand)==new,"death wand not in ghost inventory")
                local ic=EntityGetFirstComponentIncludingDisabled(wand,"ItemComponent")
                assert(ic,"death wand ItemComponent missing")
                ComponentSetValue2(ic,"inventory_slot",tonumber(sx),tonumber(sy))
                mark_copy(wand,true)
                for _,spell in ipairs(EntityGetAllChildren(wand) or {}) do
                    if EntityGetFirstComponentIncludingDisabled(spell,"ItemComponent") then mark_copy(spell,false) end
                end
                count=count+1
                first=first or wand
                if active=="1" then selected=wand end
            end
        end
        -- A player that died with no wand gets normal ghost melee/AI behavior,
        -- never a fabricated starter wand.
        if selected or first then np.SetActiveHeldEntity(new,selected or first,false,false) end
        print("EW timed ghost: copied "..count.." original death wands")
    end)
    if not ok then
        for _,wand in ipairs(copies) do if alive(wand) then destroy_scratch(wand) end end
        if alive(new) then destroy_scratch(new) end
        print("EW timed ghost: "..tostring(err))
        return nil
    end
    return new
end

function M.remove_wand(ghost)
    for _,ent in ipairs(GameGetAllInventoryItems(ghost) or {}) do
        if EntityHasTag(ent,M.wand_tag) then destroy_scratch(ent) end
    end
end
return M
