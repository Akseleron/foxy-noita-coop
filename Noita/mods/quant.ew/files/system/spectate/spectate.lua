local nickname = dofile_once("mods/quant.ew/files/system/nickname.lua")

local spectate = {}

local gui = GuiCreate()

local camera_player

local re_cam = false

local camera_player_id

local camera_target
local camera_target_entity

local cam_target

local inventory_target, inventory_owner

local has_switched = false

local attached, inventory_down, inventory_guard = false, false, false

local redo = false

local pvp
if ctx.proxy_opt.pvp then
    pvp = dofile_once("mods/quant.ew/files/system/pvp/pvp.lua")
end

local function live(ent)
    return type(ent) == "number" and ent ~= 0 and EntityGetIsAlive(ent)
end

local function cant_spectate(ent, peer_id)
    if not live(ent) then return true end
    local x, y
    if live(ctx.my_player.entity) then x,y=EntityGetTransform(ctx.my_player.entity) end
    local tx, ty = EntityGetTransform(ent)
    if tx == nil or ty == nil then return true end
    -- Recovery camera needs to work even if Noita has already destroyed
    -- our body. Use the actual camera as the distance reference instead.
    if x == nil or y == nil then x,y=GameGetCameraPos() end
    if x == nil or y == nil then x,y=tx,ty end
    local dx, dy = tx - x, ty - y
    return (
        (GameHasFlagRun("ending_game_completed") or ctx.proxy_opt.perma_death)
        and EntityHasTag(ent, "ew_notplayer")
    )
        or (EntityHasTag(ent, "polymorphed_cessation") and cam_target ~= nil and cam_target.entity ~= ent)
        or dx * dx + dy * dy >= 256000 * 256000
        or (
            ctx.proxy_opt.pvp
            and peer_id ~= nil
            and peer_id ~= ctx.my_id
            and pvp.hm_y == nil
            and pvp.players_by_floor[pvp.floor] ~= nil
            and pvp.players_by_floor[pvp.floor][peer_id]

        )
end

-- Disable only HUD visibility; truncating ".png" caused repeated file loads
-- and sometimes left broken sprite paths after a death or disconnect.
local hidden_perk_tag = "ew_foxy_hidden_perk_icon"
local function perks_ui(enable)
    if not ctx.my_player or not live(ctx.my_player.entity) then return end
    for _, child in ipairs(EntityGetAllChildren(ctx.my_player.entity) or {}) do
        if live(child) and EntityHasTag(child, "perk_entity") then
            local ui = EntityGetFirstComponentIncludingDisabled(child, "UIIconComponent")
            if ui and ui ~= 0 then
                local sprite = ComponentGetValue2(ui, "icon_sprite_file")
                -- Repair only exact legacy perk path corruption from our old
                -- spectate implementation. Never append to arbitrary textures.
                if type(sprite) == "string" and sprite:match("^data/ui_gfx/perk_icons/.+%.pn$") then
                    ComponentSetValue2(ui, "icon_sprite_file", sprite .. "g")
                end
                -- A real tag also survives serialization/death/reconnect;
                -- restore only icons previously hidden by this mod.
                if enable then
                    if ComponentHasTag(ui, hidden_perk_tag) then
                        ComponentSetValue2(ui, "display_in_hud", true)
                        ComponentRemoveTag(ui, hidden_perk_tag)
                    end
                elseif ComponentGetValue2(ui, "display_in_hud") then
                    ComponentAddTag(ui, hidden_perk_tag)
                    ComponentSetValue2(ui, "display_in_hud", false)
                end
            end
        end
    end
end

spectate.nofun = false

function spectate.disable_throwing(enable, entity)
    if entity == nil then
        entity = cam_target and cam_target.entity
    end
    if not live(entity) then return end
    if
        spectate.nofun
        and not enable
        and entity == ctx.my_player.entity
        and EntityHasTag(ctx.my_player.entity, "ew_notplayer")
    then
        return
    end
    local inv
    for _, child in ipairs(EntityGetAllChildren(entity) or {}) do
        if EntityGetName(child) == "inventory_quick" then
            inv = child
            break
        end
    end
    if not inv then return end
    for _, item in ipairs(EntityGetAllChildren(inv) or {}) do
        local com = EntityGetFirstComponentIncludingDisabled(item, "ItemComponent")
        if com and com ~= 0 then
            if entity == ctx.my_player.entity then
                ComponentSetValue2(com, "permanently_attached", enable)
            elseif enable and not ComponentGetValue2(com, "permanently_attached") then
                ComponentAddTag(com, "ew_foxy_view_lock")
                ComponentSetValue2(com, "permanently_attached", true)
            elseif not enable and ComponentHasTag(com, "ew_foxy_view_lock") then
                ComponentRemoveTag(com, "ew_foxy_view_lock")
                ComponentSetValue2(com, "permanently_attached", false)
            end
        end
    end
end

-- A view belongs to exactly one remote body. Leaving it never sets mActive
-- on the player, on the next teammate, or on a replacement after revival.
local function close_view()
    if live(inventory_owner) and inventory_owner ~= ctx.my_player.entity then
        if attached then spectate.disable_throwing(false, inventory_owner) end
        if inventory_target and inventory_target == EntityGetFirstComponentIncludingDisabled(
            inventory_owner, "InventoryGuiComponent", "ew_foxy_spectator_gui") then
            EntityRemoveComponent(inventory_owner, inventory_target)
        end
    end
    inventory_target, inventory_owner, attached, inventory_guard = nil, nil, false, false
end

local function bind_view(entity)
    local gui = EntityGetFirstComponentIncludingDisabled(entity, "InventoryGuiComponent", "ew_foxy_spectator_gui")
    if inventory_owner == entity and gui and gui ~= 0 and gui == inventory_target then return false end
    close_view()
    inventory_owner = entity
    local controls = EntityGetFirstComponentIncludingDisabled(entity, "ControlsComponent")
    if controls and controls ~= 0 then
        -- Clear clicks queued before the camera switch, including the last
        -- input received before an outage or a serialized polymorph.
        for _, name in ipairs({"Inventory", "Interact", "Action", "LeftClick", "RightClick"}) do
            ComponentSetValue2(controls, "mButtonDown"..name, false)
            ComponentSetValue2(controls, "mButtonFrame"..name, GameGetFrameNum() - 2)
        end
    end
    inventory_target = gui
    if not gui or gui == 0 then
        inventory_target = EntityAddComponent2(entity, "InventoryGuiComponent", {_tags = "ew_foxy_spectator_gui"})
    end
    if inventory_target and inventory_target ~= 0 then ComponentSetValue2(inventory_target, "mActive", false) end
    return true
end

-- A second active inventory GUI consumes the local Tab and paints its
-- editor BEFORE post-update. Run only the observed HUD during that native
-- step. Never enable an inventory that another system had already disabled.
local hidden_body, hidden_gui
local function reveal()
    local body, id = hidden_body, hidden_gui
    hidden_body, hidden_gui = nil, nil
    if live(body) and id == EntityGetFirstComponentIncludingDisabled(body, "InventoryGuiComponent")
        and not (ctx.my_player and body == ctx.my_player.entity
                 and (ctx.is_texting or ctx.recovery_guard_active)) then
        EntitySetComponentIsEnabled(body, id, true)
    end
end

local function close_local_editor(me)
    if ctx.is_wand_pickup then return end
    local own = EntityGetFirstComponentIncludingDisabled(me, "InventoryGuiComponent")
    if own and own ~= 0 and ComponentGetValue2(own, "mActive") then
        ComponentSetValue2(own, "mActive", false)
    end
end

-- The normal upper strip belongs to the local player. The lower slot
-- remains Noita's read-only teammate toolbar. Keep vitals visible without
-- a second controller for the same key. This label never takes clicks.
local vitals
local function show_vitals(me)
    local damage = EntityGetFirstComponent(me, "DamageModelComponent")
    if not damage or damage == 0 or EntityHasTag(me, "ew_notplayer") then return end
    local hp = ComponentGetValue2(damage, "hp")
    local max = ComponentGetValue2(damage, "max_hp")
    if not hp or not max or max <= 0 or hp <= 0 then return end
    local ru = GameTextGetTranslatedOrNot("$current_language") == "русский"
    local low = hp <= max * 0.25
    local line = (ru and "Мои ОЗ " or "My HP ") .. math.ceil(hp * 25) .. "/" .. math.ceil(max * 25)
    local air = ComponentGetValue2(damage, "air_in_lungs")
    local limit = ComponentGetValue2(damage, "air_in_lungs_max")
    if limit and limit > 0 and air and air < limit then
        line = line .. (ru and "  Воздух " or "  Air ") .. math.max(0, math.ceil(100 * air / limit)) .. "%"
        low = low or air < limit * 0.25
    else
        local wallet = EntityGetFirstComponent(me, "WalletComponent")
        if wallet and wallet ~= 0 then
            line = line .. (ru and "  Золото " or "  Gold ") .. ComponentGetValue2(wallet, "money")
        end
    end
    vitals = vitals or GuiCreate()
    GuiStartFrame(vitals)
    local w = GuiGetScreenDimensions(vitals)
    if ctx.hud then line = ctx.hud.line(vitals, line, w * 0.36) end
    local tw = GuiGetTextDimensions(vitals, line)
    if low then GuiColorSetForNextWidget(vitals, 1, 0.49, 0.36, 1) end
    GuiText(vitals, w - tw - 9, 8, line)
end

local function inspect_inventory(entity)
    local changed = bind_view(entity)
    local me = ctx.my_player.entity
    local controls = EntityGetFirstComponent(me, "ControlsComponent")
    local down, press
    if controls and controls ~= 0 and ComponentGetValue2(controls, "enabled") then
        -- The local controls respect remapped inventory keys and gamepads.
        down = ComponentGetValue2(controls, "mButtonDownInventory")
        press = down and not inventory_down
    else
        -- A carried heart or AI ghost has no active player controls.
        press = InputIsKeyJustDown(43)
            or (not ModSettingGet("quant.ew.no_gamepad") and InputIsJoystickButtonJustDown(0, 16))
    end
    -- Controls are disabled both for ghost spectators and for a living
    -- guest during recovery. The latter must not take the ghost Tab path.
    -- Ignore the first stale sample on return and wait for a fresh edge.
    if ctx.recovery_guard_active then
        press, inventory_guard = false, true
    elseif inventory_guard then
        press, down = false, true
        if not ctx.is_texting then inventory_guard = false end
    end
    inventory_down = down
    -- The engine may open our GUI for a wand comparison. It is not a request
    -- to open the other inventory. Never derive the toggle from either GUI.
    close_local_editor(me)
    if not inventory_target or inventory_target == 0 then return end
    local active = ComponentGetValue2(inventory_target, "mActive")
    local was_open = attached
    if ctx.recovery_guard_active then
        attached = false
    elseif press and not changed and not ctx.is_texting then
        attached = not attached
    elseif not active then
        attached = false -- the user closed the view with Escape
    end
    if active ~= attached then ComponentSetValue2(inventory_target, "mActive", attached) end
    if was_open or attached then spectate.disable_throwing(attached, entity) end
    if not ctx.is_wand_pickup and not ctx.is_texting and not ctx.recovery_guard_active then
        local own = EntityGetFirstComponent(me, "InventoryGuiComponent")
        if own and own ~= 0 then
            show_vitals(me)
            hidden_body, hidden_gui = me, own
            EntitySetComponentIsEnabled(me, own, false)
        end
    end
end

local function eligible_players()
    local players={}
    for peer_id,p in pairs(ctx.players) do
        if not p.dc and not cant_spectate(p.entity,peer_id) then
            players[#players+1]={id=peer_id,p=p}
        end
    end
    table.sort(players,function(a,b) return tostring(a.id)<tostring(b.id) end)
    return players
end

local function get_me(players)
    players=players or eligible_players()
    for i,entry in ipairs(players) do
        if entry.id==ctx.my_id then return entry.id,i end
    end
    if #players>0 then return players[1].id,1 end
    return -1,-1
end

local emergency_free=false
local function set_camera_free(enable)
    if not live(ctx.my_player.entity) then
        GameSetCameraFree(true)
        emergency_free=true
        return
    elseif emergency_free then
        GameSetCameraFree(false)
        emergency_free=false
    end
    local cam = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "PlatformShooterPlayerComponent")
    if EntityHasTag(ctx.my_player.entity, "polymorphed_cessation") then
        return
    end
    if cam ~= nil then
        ComponentSetValue2(cam, "center_camera_on_this_entity", not enable)
        ComponentSetValue2(cam, "move_camera_with_aim", not enable)
    end
end

local function set_camera_position(x, y)
    if not live(ctx.my_player.entity) then
        GameSetCameraFree(true)
        emergency_free=true
        GameSetCameraPos(x,y)
        return
    end
    local cam = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "PlatformShooterPlayerComponent")
    if cam == nil then
        cam = EntityAddComponent2(
            ctx.my_player.entity,
            "PlatformShooterPlayerComponent",
            { center_camera_on_this_entity = false, move_camera_with_aim = false }
        )
    end
    if cam ~= nil then
        EntitySetComponentIsEnabled(ctx.my_player.entity, cam, true)
        ComponentSetValue2(cam, "mDesiredCameraPos", x, y)
    end
end

local function target()
    if not cam_target or not live(cam_target.entity) then redo=true;return end
    if not live(ctx.my_player.entity) then
        -- The player body no longer exists, so component-based camera
        -- control/inventory attachment is unsafe. Follow the surviving peer.
        local x,y=EntityGetTransform(cam_target.entity)
        if x and y then set_camera_position(x,y) end
        camera_target=cam_target
        camera_target_entity=cam_target.entity
        return
    end
    if cam_target.entity == ctx.my_player.entity and not EntityHasTag(ctx.my_player.entity, "ew_notplayer") then
        perks_ui(true)
        local sprite = EntityGetFirstComponent(ctx.my_player.entity, "SpriteComponent", "ew_nickname")
        if sprite ~= nil and not EntityHasTag(ctx.my_player.entity, "ew_notplayer") then
            nickname.clear(ctx.my_player.entity)
        end
        set_camera_free(false)
        if camera_target == nil then
            camera_target = ctx.my_player
        elseif camera_target_entity ~= ctx.my_player.entity then
            local audio = live(camera_target_entity) and EntityGetFirstComponent(camera_target_entity, "AudioListenerComponent") or nil
            local audio_n = EntityAddComponent2(cam_target.entity, "AudioListenerComponent")
            if audio == nil then
                ComponentSetValue2(audio_n, "z", -60)
            else
                ComponentSetValue2(audio_n, "z", ComponentGetValue2(audio, "z"))
            end
            --local keep_alive = EntityGetFirstComponent(camera_target.entity, "StreamingKeepAliveComponent")
            if audio ~= nil then EntityRemoveComponent(camera_target_entity, audio) end
            --if keep_alive ~= nil then
            --    EntityRemoveComponent(camera_target.entity, keep_alive)
            --end
            camera_target = cam_target
        end
        camera_target_entity=cam_target.entity
        return
    end
    set_camera_free(true)
    if cam_target == nil or not EntityGetIsAlive(cam_target.entity) then
        redo = true
        return
    end
    local my_x, my_y = GameGetCameraPos()
    local mx, my
    local to_x, to_y = EntityGetTransform(cam_target.entity)
    if to_x == nil then
        return
    end
    if GameGetIsGamepadConnected() then
        mx, my = InputGetJoystickAnalogStick(0, 1)
        mx, my = mx * 200 + to_x, my * 200 + to_y
    else
        mx, my = DEBUG_GetMouseWorld()
    end
    local t_x, t_y = to_x + (mx - to_x) / 5, to_y + (my - to_y) / 5
    local dx, dy = t_x - my_x, t_y - my_y
    local di = dx * dx + dy * dy
    if di > 512 * 512 then
        set_camera_position(to_x, to_y)
    else
        local cos, sin = dx / 512, dy / 512
        local d = math.sqrt(di)
        dx, dy = d * cos, d * sin
        set_camera_position(my_x + dx, my_y + dy)
    end
    if camera_target == nil then
        camera_target = ctx.my_player
    end
    if camera_target_entity ~= cam_target.entity or redo then
        redo = false
        if EntityHasTag(ctx.my_player.entity, "ew_notplayer") then
            if cam_target.entity ~= ctx.my_player.entity then
                spectate.disable_throwing(false, ctx.my_player.entity)
            end
        end
        if cam_target == ctx.my_player then
            perks_ui(true)
        else
            if not EntityHasTag(ctx.my_player.entity, "ew_notplayer") then
                nickname.add_label(ctx.my_player.entity, ctx.my_player.name, "data/fonts/font_pixel_white.xml", 0.75)
            end
        end
        local audio = live(camera_target_entity) and EntityGetFirstComponent(camera_target_entity, "AudioListenerComponent") or nil
        --local keep_alive = EntityGetFirstComponent(camera_target.entity, "StreamingKeepAliveComponent")
        if audio ~= nil then
            local audio_n = EntityAddComponent2(cam_target.entity, "AudioListenerComponent")
            ComponentSetValue2(audio_n, "z", ComponentGetValue2(audio, "z"))
            if audio ~= nil then EntityRemoveComponent(camera_target_entity, audio) end
            --if camera_target.entity ~= ctx.my_player.entity and keep_alive ~= nil and not EntityHasTag(camera_target.entity, "ew_notplayer") then
            --    EntityRemoveComponent(camera_target.entity, keep_alive)
            --end
            --if cam_target.entity ~= ctx.my_player.entity and not EntityHasTag(cam_target, "ew_notplayer") then
            --    EntityAddComponent2(cam_target.entity, "StreamingKeepAliveComponent")
            --end
        else
            local audio_n = EntityAddComponent2(cam_target.entity, "AudioListenerComponent")
            ComponentSetValue2(audio_n, "z", -60)
        end
    end
    camera_target = cam_target
    camera_target_entity=cam_target.entity
end

local function set_camera_pos(players)
    players=players or eligible_players()
    if #players==0 then cam_target=nil;camera_player,camera_player_id=-1,-1;return end
    local entry=players[camera_player]
    if not entry then
        camera_player_id,camera_player=get_me(players)
        entry=players[camera_player]
    end
    if not entry then return end
    -- Re-resolve by current roster each frame, never keep a killed entity
    -- or wrong array index after a reconnect/poly replacement.
    cam_target=entry.p
    camera_player_id=entry.id
    re_cam=false
    target()
end

local function update_i(players)
    players=players or eligible_players()
    for i,entry in ipairs(players) do
        if entry.id==camera_player_id then
            camera_player=i
            re_cam=true
            return
        end
    end
    camera_player_id,camera_player=get_me(players)
    re_cam=true
end

local last_ent

-- Host recovery command: queue the ordinary safe reset, without touching
-- the local body or inventory. If dead, get_me picks an eligible peer.
function spectate.reset_camera()
    ctx.stop_cam=true
    redo=true
end

function spectate.on_world_update()
    if hidden_gui then reveal() end
    if ctx.run_ended then return end
    local players=eligible_players()
    local last_len=#players
    if last_ent ~= ctx.my_player.entity or camera_player == nil or ctx.stop_cam then
        last_ent=ctx.my_player.entity
        camera_player_id,camera_player=get_me(players)
        re_cam=true
        ctx.stop_cam=false
    end
    update_i(players)
    if camera_player==-1 then
        close_view()
        ctx.spectating_over_peer_id=nil
        return
    end

    if not ctx.is_texting then
        if
            InputIsKeyJustDown(tonumber(ModSettingGet("quant.ew.rebind_lspectate") or 54))
            or (not ModSettingGet("quant.ew.no_gamepad") and InputIsJoystickButtonJustDown(0, 13))
        then
            camera_player = camera_player - 1
            if camera_player < 1 then
                camera_player = last_len
            end

            has_switched = true
            re_cam = true
        elseif
            InputIsKeyJustDown(tonumber(ModSettingGet("quant.ew.rebind_rspectate") or 55))
            or (not ModSettingGet("quant.ew.no_gamepad") and InputIsJoystickButtonJustDown(0, 14))
        then
            camera_player = camera_player + 1
            if camera_player > last_len then
                camera_player = 1
            end

            has_switched = true
            re_cam = true
        elseif InputIsKeyJustDown(tonumber(ModSettingGet("quant.ew.rebind_sspectate") or 56)) then
            camera_player_id, camera_player = get_me(players)
            re_cam = true
        elseif InputIsKeyJustDown(tonumber(ModSettingGet("quant.ew.rebind_mspectate") or 52)) then
            local mx, my = DEBUG_GetMouseWorld()
            local ent = EntityGetClosestWithTag(mx, my, "ew_peer")
            local p=ent and ent~=0 and player_fns.get_player_data_by_local_entity_id(ent)
            if p and not p.dc and not cant_spectate(p.entity,p.peer_id) then
                camera_player_id=p.peer_id
                update_i(players)
                re_cam=true
            end
        end
    end
    set_camera_pos(players)
    ctx.spectating_over_peer_id = camera_player_id ~= -1 and camera_player_id or nil
    if not cam_target or not live(cam_target.entity) or not live(ctx.my_player.entity) then
        close_view()
        return
    end

    if GameHasFlagRun("ew_flag_notplayer_active") and not has_switched and (not ctx.proxy_opt.no_notplayer or EntityHasTag(ctx.my_player.entity,"ew_foxy_timeout_ghost")) then
        GuiStartFrame(gui)
        GuiZSet(gui, 11)
        local w, h = GuiGetScreenDimensions(gui)
        local text
        if GameGetIsGamepadConnected() then
            text = "Use d-pad-left and d-pad-right keys to spectate over other players."
        else
            text = "Use ',' and '.' keys to spectate over other players, '/' for self, ' for spectate closest to cursor"
        end
        local tw, th = GuiGetTextDimensions(gui, text)
        GuiText(gui, w - 2 - tw, h - 1 - th, text)
    end
    if cam_target.entity ~= ctx.my_player.entity then
        inspect_inventory(cam_target.entity)
        perks_ui(false)
    else
        close_view()
        inventory_down = false
        if GameGetFrameNum() % 10 ~= 0 then return end
        for peer_id, data in pairs(ctx.players) do
            if peer_id ~= ctx.my_id and live(data.entity) and data.entity ~= ctx.my_player.entity then
                local audio = EntityGetFirstComponent(data.entity, "AudioListenerComponent")
                local inv_target = EntityGetFirstComponent(data.entity, "InventoryGuiComponent", "ew_foxy_spectator_gui")
                --local keep_alive = EntityGetFirstComponent(data.entity, "StreamingKeepAliveComponent")
                if audio ~= nil then
                    EntityRemoveComponent(data.entity, audio)
                end
                --if keep_alive ~= nil and not EntityHasTag(data.entity, "ew_notplayer") then
                --    EntityRemoveComponent(data.entity, keep_alive)
                --end
                if inv_target ~= nil then
                    EntityRemoveComponent(data.entity, inv_target)
                end
            end
        end
    end
end

function spectate.on_world_update_post()
    if hidden_gui then reveal() end
    if not inventory_owner or not inventory_target or inventory_target == 0 or ctx.run_ended then return end
    local me = ctx.my_player and ctx.my_player.entity
    if me == last_ent and me ~= inventory_owner and live(me) and live(inventory_owner) then
        close_local_editor(me)
    end
end

return spectate
