local wire = dofile_once("mods/quant.ew/files/core/wire_fields.lua")
local polymorph = dofile_once("mods/quant.ew/files/system/polymorph/polymorph.lua")
local base64 = dofile_once("mods/quant.ew/files/resource/base64.lua")
local perk_fns = dofile_once("mods/quant.ew/files/core/perk_fns.lua")
local nickname = dofile_once("mods/quant.ew/files/system/nickname.lua")
local spectate = dofile_once("mods/quant.ew/files/system/spectate/spectate.lua")
local statue_transport = dofile_once("mods/quant.ew/files/system/heart_statue/transport.lua")
local revive_rules = dofile_once("mods/quant.ew/files/system/heart_statue/revive_rules.lua")
local death_wallet = dofile_once("mods/quant.ew/files/system/gold_share/death_wallet.lua")
local timed_ghost = dofile_once("mods/quant.ew/files/system/heart_statue/timeout_ghost.lua")
local death_wands = dofile_once("mods/quant.ew/files/system/heart_statue/death_wands.lua")
local ghost_timer, ghost_resume_pending, ghost_last_elapsed, terrain_wait_item
local ghost_revive_retry=0
local ghost_elapsed_key="ew_foxy_ghost_elapsed_v1"
local ghost_elapsed_saved
-- Budget for observed network stalls, cumulative for this loose heart.
-- Process downtime has no trustworthy monotonic clock; never add it.
local grace_key="ew_foxy_heart_grace_used_v1"
local grace_limit=5*60*60
local grace_used,blocked_at,last_sample
local function save_ghost_elapsed(elapsed,force)
    elapsed=math.max(0,math.min(timed_ghost.timeout,elapsed or 0))
    if ghost_elapsed_saved==nil then ghost_elapsed_saved=tonumber(GlobalsGetValue(ghost_elapsed_key,"0")) or 0 end
    -- A save/reload can occur before the next whole second. Write only
    -- for a progressing local heart; no writes for living players.
    if force or elapsed~=ghost_elapsed_saved then
        ghost_elapsed_saved=elapsed
        GlobalsSetValue(ghost_elapsed_key,tostring(elapsed))
    end
end

local function reset_ghost_timer()
    terrain_wait_item=nil
    ghost_timer,ghost_resume_pending,ghost_last_elapsed=nil,nil,nil
    ghost_revive_retry=0
    if (grace_used or 0)>0 or GlobalsGetValue(grace_key,"0")~="0" then GlobalsSetValue(grace_key,"0") end
    grace_used,blocked_at,last_sample=0,nil,nil
    save_ghost_elapsed(0,true)
end

-- Entity IDs are transient. A checkpoint belongs to the current death,
-- not to the native ID that happened to be present when the hook ran.
-- Keep the last *observed* sample; the next now() may include a long stall.
local function pause_ghost_timer()
    terrain_wait_item=nil
    if ghost_timer then
        save_ghost_elapsed(ghost_last_elapsed or 0,true)
        ghost_timer=nil
        ghost_resume_pending=true
    end
end

local function account_recovery(now,blocked)
    local last=blocked_at or last_sample or now
    blocked_at=blocked and now or nil
    last_sample=now
    local span=math.max(0,now-last)
    if span==0 then return end
    if not grace_used then
        local used=tonumber(GlobalsGetValue(grace_key,"0")) or 0
        grace_used=math.max(0,math.min(grace_limit,used))
    end
    local free=math.min(span,grace_limit-grace_used)
    if free>0 then
        grace_used=grace_used+free
        GlobalsSetValue(grace_key,tostring(grace_used))
    end
    if span>free then
        local elapsed=tonumber(GlobalsGetValue(ghost_elapsed_key,"0")) or 0
        save_ghost_elapsed(elapsed+(span-free),false)
        ghost_resume_pending=true
    end
end

local function pause_missing_heart()
    pause_ghost_timer()
    if not ghost_resume_pending or ctx.proxy_opt.heart_no_ghost then return end
    if (not ctx.is_host and ctx.proxy_opt.foxy_recovering) or ctx.recovery_guard_active then
        account_recovery(timed_ghost.now(),true)
    else
        if blocked_at then account_recovery(timed_ghost.now(),false) end
        last_sample=nil
    end
end

local function load_ghost_timer(item)
    if ctx.proxy_opt.no_notplayer and GameHasFlagRun("ew_flag_notplayer_active") then
        -- The local spawn callback may precede rebinding the heart. Do not
        -- discard a checkpoint just because this first entity lacks its tag.
        local heart=item and item~=0 and EntityGetIsAlive(item) and EntityHasTag(item,"heart_statue")
        if heart then GameRemoveFlagRun("ew_foxy_timeout_ghost") end
        if not ctx.proxy_opt.heart_no_ghost and not GameHasFlagRun("ew_foxy_timeout_ghost")
            and (heart or GlobalsGetValue("ew_local_player_dead","")~="") then
            ghost_resume_pending=true
            pause_missing_heart()
            return
        end
    end
    reset_ghost_timer()
end

local rpc = net.new_rpc_namespace()
local owner_status=dofile_once("mods/quant.ew/files/system/local_health/owner_status.lua")
local party_end = dofile_once("mods/quant.ew/files/system/local_health/party_end.lua")
local debug_rpc = net.new_rpc_namespace_with_id("foxy_debug_revive_v1_", true)
local debug_policy = dofile_once("mods/quant.ew/files/system/local_health/debug_revive.lua")
local debug_controller=debug_policy.new()
local rescue_panel=dofile_once("mods/quant.ew/files/system/local_health/rescue_panel.lua").new()
local debug_death_token, debug_last_body, debug_reason
local emergency_body=dofile_once("mods/quant.ew/files/system/local_health/emergency_body.lua")
local death_escrow=dofile_once("mods/quant.ew/files/system/local_health/death_escrow.lua")
local ghost_inventory=dofile_once("mods/quant.ew/files/system/local_health/ghost_inventory.lua")
local live_checkpoint=emergency_body.new()
local emergency_record, escrow_recovery, missing_since, checked_missing
local function escrow_scope()
    return tostring(ctx.my_id)..":"..tostring(ctx.proxy_opt.world_num or "")..":"..tostring(StatsGetValue("world_seed") or "")
end
local function live_seed() return tostring(StatsGetValue("world_seed") or "") end
local function local_valid(e) return e and e~=0 and EntityGetIsAlive(e) end

local debug_remote, debug_pending = {}, {}
local function debug_allowed()
    return not ctx.proxy_opt.pvp and not ctx.proxy_opt.perma_death and not ctx.run_ended and not ctx.biome_pending
        and not GameHasFlagRun("ending_game_completed") and not GameHasFlagRun("ew_kill_player")
end
local function debug_is_dead()
    if (emergency_record or escrow_recovery) and not local_valid(ctx.my_player and ctx.my_player.entity) then return true end
    if not GameHasFlagRun("ew_flag_notplayer_active") then return false end
    local e=ctx.my_player and ctx.my_player.entity
    if not e or e==0 or not EntityGetIsAlive(e) then return true end
    return EntityHasTag(e,"heart_statue") or EntityHasTag(e,"ew_notplayer")
end
local function debug_episode()
    if not debug_is_dead() then
        if owner_status.heart(ctx.my_player and ctx.my_player.entity) then
            if debug_reason~="conflict" then
                print("Foxy EW: local heart without matching death state")
                debug_controller:leave()
            end
            debug_reason="conflict"
            debug_death_token=nil
            return ""
        end
        if debug_death_token and local_valid(ctx.my_player and ctx.my_player.entity) then
            debug_controller:follow(ctx.my_player.entity,GameGetFrameNum())
        end
        debug_death_token=nil
        debug_last_body=nil
        debug_reason=nil
        emergency_record=nil
        escrow_recovery=nil
        return ""
    end
    if not debug_death_token then
        local index=(tonumber(GlobalsGetValue("ew_foxy_debug_death_seq","0")) or 0)+1
        debug_reason=nil
        if owner_status.heart(ctx.my_player and ctx.my_player.entity) and GlobalsGetValue("ew_local_player_dead","")=="" then
            debug_reason="archive"
            print("Foxy EW: heart without archived player, automatic restore blocked")
        end
        debug_death_token=(escrow_recovery and "escrow:" or emergency_record and "fallback:" or "")..tostring(index)
        GlobalsSetValue("ew_foxy_debug_death_seq",tostring(index))
    end
    local e=ctx.my_player and ctx.my_player.entity
    if e and e~=0 and EntityGetIsAlive(e) then
        local x,y=EntityGetTransform(e)
        local gold=death_wallet.get(e)
        if type(x)=="number" and type(y)=="number" and type(gold)=="number" then
            debug_last_body={x=x,y=y,gold=gold}
        end
    end
    return debug_death_token
end
-- A form is displayed by the host, but computed again by the owner before
-- executing. A click for a carried heart must not act on its later ghost.
local function debug_form(token)
    if debug_reason=="conflict" then return "heart" end
    if not token or token=="" then return debug_reason and "after" or "alive" end
    if escrow_recovery then return "escrow" end
    if emergency_record then return "fallback" end
    local e=ctx.my_player and ctx.my_player.entity
    if not local_valid(e) then return "missing" end
    if EntityHasTag(e,"heart_statue") then
        if revive_rules.awaiting_revival and revive_rules.awaiting_revival(e) then return "returning" end
        if terrain_wait_item==e then return "terrain" end
        if EntityGetRootEntity(e)~=e or statue_transport.is_carried and statue_transport.is_carried(e) then return "held" end
        return "heart"
    end
    return "ghost"
end

debug_rpc.opts_reliable()
function debug_rpc.episode(token,stamp,form,reason,run)
    local peer=ctx.rpc_peer_id
    if not ctx.is_host or not peer or peer==ctx.my_id or type(token)~="string" or #token>32 then return end
    if not ctx.ready or ctx.run_ended or ctx.biome_pending or not run or run~=party_end.scope() or not ctx.players[peer]
        or ctx.players[peer].dc or (ctx.foxy_await_welcome and ctx.foxy_await_welcome[peer])
        or type(stamp)~="number" or stamp<1 or stamp%1~=0 then return end
    if form~=nil and (type(form)~="string" or #form>16) then return end
    if reason~=nil and (type(reason)~="string" or #reason>16) then return end
    local previous=debug_remote[peer]
    if previous and previous.stamp and stamp<=previous.stamp then return end
    if token=="" then
        form=reason=="conflict" and "heart" or reason and "after" or "alive"
        if reason then rescue_panel:notice(peer,reason,debug_controller.now()) end
    elseif token:sub(1,7)=="escrow:" then form="escrow"
    elseif token:sub(1,9)=="fallback:" then form="fallback"
    elseif not form then form=net.rpc_report and "unknown" or "heart" end
    -- A heart without a verified archive must not keep the living
    -- spawn placeholder either. This veto never issues a restore offer.
    if owner_status.heart(ctx.players[peer].entity) then
        local p=ctx.players[peer]
        p.status=p.status or {}
        p.status.is_alive=false
    end
    local pending=debug_pending[peer]
    if pending and token~="" and pending.token~=token then debug_pending[peer]=nil end
    debug_remote[peer]={token=token,stamp=stamp,form=form,reason=reason,received=debug_controller.now()}
end
debug_rpc.opts_reliable()
debug_rpc.opts_everywhere()
function debug_rpc.rescue(target,token,stamp,form,run)
    if not run or run~=party_end.scope() then return end
    if ctx.rpc_peer_id~=ctx.host_id or not ctx.host_id or ctx.host_id==0 or target~=ctx.my_id then return end
    if not debug_allowed() then
        if token and token==debug_death_token and not debug_policy.waiting(ctx,net) then
            debug_controller:send(net,ctx.host_id,debug_rpc.result,token,false,stamp,"authority",run)
        end
        return
    end
    debug_controller:receive(ctx.rpc_peer_id,ctx.host_id,target,ctx.my_id,token,
        debug_death_token,debug_is_dead(),stamp,form)
end
debug_rpc.opts_reliable()
debug_rpc.opts_everywhere()
function debug_rpc.result(token,success,stamp,reason,run)
    if not run or run~=party_end.scope() then return end
    if not ctx.is_host or type(success)~="boolean" then return end
    local peer=ctx.rpc_peer_id
    local pending=debug_pending[peer]
    if not pending or pending.token~=token or pending.stamp~=stamp
        or debug_controller.now()>=pending.expires+30 then return end
    debug_pending[peer]=nil
    local current=debug_remote[peer]
    if current and ((current.token~="" and current.token~=token) or current.form=="after") then return end
    if type(reason)~="string" or #reason>16 then reason="failed" end
    rescue_panel:notice(peer,success and "ok" or reason,debug_controller.now())
    local player=ctx.players[peer]
    local ru=GameTextGetTranslatedOrNot("$current_language")=="русский"
    local label=ru and (success and "Воскрешён " or "Не удалось вернуть игрока ")
        or (success and "Rescued " or "Could not restore ")
    GamePrint(label..tostring(player and player.name or peer))
    if success and not (current and current.stamp and stamp and current.stamp>stamp and current.token=="") then
        debug_remote[peer]={token="",form="alive",stamp=current and current.stamp or stamp,received=debug_controller.now()}
    end
end

dofile_once("data/scripts/status_effects/status_list.lua")

local cos = dofile_once("mods/quant.ew/files/system/player/player_cosmetics.lua")

local status_effects = status_effects

local module = {}

local last_damage_info = { 0, "unknown", 1 }

local pvp
if ctx.proxy_opt.pvp then
    pvp = dofile_once("mods/quant.ew/files/system/pvp/pvp.lua")
end

util.add_cross_call("ew_damage_message", function(message, entity_thats_responsible)
    last_damage_info = { GameGetFrameNum(), message, entity_thats_responsible }
    if ctx.proxy_opt.pvp then
        local maybe_player = player_fns.get_player_data_by_local_entity_id(entity_thats_responsible)
        if maybe_player ~= nil and maybe_player.peer_id ~= ctx.my_id then
            pvp.last_damage = maybe_player.peer_id
        end
    end
end)

--[[function module.on_player_died(player_entity)
    -- This would be a good place to put on death logic
    -- BUT... player entity is already dead at this point, so it's a bit problematic to do stuff.
    -- Also inventory items seem to be borked.
end]]

local function get_gold()
    return death_wallet.get(ctx.my_player.entity)
end

local function set_gold(gold)
    return death_wallet.set(ctx.my_player.entity,gold)
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.remove_homing(clear_area, x, y, generation)
    if type(clear_area) ~= "boolean" or not wire.position(x, y)
        or generation ~= (tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) or 0) then return end
    for _, proj in pairs(EntityGetInRadiusWithTag(x, y, 512, "player_projectile")) do
        local homing = EntityGetFirstComponentIncludingDisabled(proj, "HomingComponent")
        if homing ~= nil and ComponentGetValue2(homing, "target_tag") ~= "ew_peer" then
            EntitySetComponentIsEnabled(proj, homing, false)
        end
    end
    if clear_area then
        LoadPixelScene("mods/quant.ew/files/system/local_health/revive.png", "", x - 6, y - 13, "", true, true)
    end
end

-- A reliable event may trail a newer player position after an outage.
local function remove_homing(clear_area)
    local x, y = EntityGetTransform(ctx.my_player.entity)
    rpc.remove_homing(clear_area, x, y, tonumber(SessionNumbersGetValue("NEW_GAME_PLUS_COUNT")) or 0)
end

local function remove_stuff(ent)
    if ent == nil then
        ent = ctx.my_player.entity
    end
    for _, child in ipairs(EntityGetAllChildren(ent) or {}) do
        if not EntityHasTag(child, "perk_entity") then
            local com = EntityGetFirstComponentIncludingDisabled(child, "GameEffectComponent")
            local comt = EntityGetFirstComponentIncludingDisabled(child, "LifetimeComponent")
            if
                (
                    com ~= nil
                    and ComponentGetValue2(com, "frames") ~= -1
                    and ComponentGetValue2(com, "frames") < 60 * 60 * 60
                )
                or (comt ~= nil and ComponentGetValue2(comt, "lifetime") ~= -1 and ComponentGetValue2(comt, "lifetime") < 60 * 60 * 60)
                or EntityHasTag(child, "projectile")
            then
                EntityKill(child)
            end
        end
    end
    if EntityGetFirstComponent(ent, "StatusEffectDataComponent") ~= nil then
        for _, effect in pairs(status_effects) do
            if EntityGetIsAlive(ent) then
                EntityRemoveStainStatusEffect(ent, effect.id)
                EntityRemoveIngestionStatusEffect(ent, effect.id)
            end
        end
    end
    local damage_model = EntityGetFirstComponentIncludingDisabled(ent, "DamageModelComponent")
    if damage_model ~= nil then
        ComponentSetValue2(damage_model, "mFireProbability", 0)
        ComponentSetValue2(damage_model, "mFireFramesLeft", 0)
        ComponentSetValue2(damage_model, "air_in_lungs", ComponentGetValue2(damage_model, "air_in_lungs_max"))
    end
end

local function set_camera_free(enable, entity, dont)
    local cam = EntityGetFirstComponentIncludingDisabled(entity, "PlatformShooterPlayerComponent")
    if cam ~= nil then
        ComponentSetValue2(cam, "center_camera_on_this_entity", not enable)
        ComponentSetValue2(cam, "move_camera_with_aim", not enable)
    elseif not dont then
        GameSetCameraFree(true)
    end
end

local function end_poly_effect(ent)
    local serialized
    for _, child in ipairs(EntityGetAllChildren(ent) or {}) do
        local game_effect_comp = EntityGetFirstComponentIncludingDisabled(child, "GameEffectComponent")
        if game_effect_comp then
            local effect = ComponentGetValue2(game_effect_comp, "effect")
            if
                effect == "POLYMORPH"
                or effect == "POLYMORPH_RANDOM"
                or effect == "POLYMORPH_UNSTABLE"
                or effect == "POLYMORPH_CESSATION"
            then
                serialized = ComponentGetValue2(game_effect_comp, "mSerializedData")
                if serialized ~= nil and string.len(serialized) ~= 0 then
                    break
                end
            end
        end
    end
    if serialized == nil or string.len(serialized) == 0 then
        return
    end
    local x, y = EntityGetTransform(ent)
    local new_ent = util.deserialize_entity(base64.decode(serialized), x, y)
    GameSetCameraFree(true)
    np.SetPlayerEntity(new_ent)
    async(function()
        wait(1)
        GameSetCameraFree(false)
    end)
    EntityKill(ent)
    return new_ent
end

local function do_switch_effect(short)
    -- Make an effect
    if not EntityGetIsAlive(ctx.my_player.entity) then
        return
    end
    local x, y = EntityGetTransform(ctx.my_player.entity)
    rpc.switch_effect(x, y, short)
    if short then
        LoadGameEffectEntityTo(
            ctx.my_player.entity,
            "mods/quant.ew/files/system/local_health/notplayer/safe_effect2.xml"
        )
    else
        LoadGameEffectEntityTo(
            ctx.my_player.entity,
            "mods/quant.ew/files/system/local_health/notplayer/safe_effect.xml"
        )
    end
end

local function remove_inventory()
    local children = EntityGetAllChildren(ctx.my_player.entity)
    for _, child in pairs(children or {}) do
        if EntityGetName(child) == "inventory_quick" then
            local inv = EntityGetAllChildren(child)
            if inv ~= nil then
                for _, item in pairs(inv) do
                    EntityKill(item)
                end
            end
        end
    end
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.add_nickname_change_cursor()
    nickname.add_label(
        ctx.rpc_player_data.entity,
        ctx.rpc_player_data.name,
        "mods/quant.ew/files/resource/font_pixel_runes.xml",
        0.75,
        0.75
    )

    if ctx.my_id ~= ctx.rpc_peer_id then
        LoadGameEffectEntityTo(ctx.rpc_player_data.entity, "mods/quant.ew/files/system/spectate/no_tinker.xml")
        for _, child in ipairs(EntityGetAllChildren(ctx.rpc_player_data.entity) or {}) do
            if EntityGetName(child) == "cursor" then
                local sprite = EntityGetFirstComponentIncludingDisabled(child, "SpriteComponent")
                ComponentSetValue2(
                    sprite,
                    "image_file",
                    "mods/quant.ew/files/system/player/tmp/" .. ctx.rpc_peer_id .. "_cursor.png"
                )
                break
            end
        end
    end
end

local function remove_healthbar_locally()
    EntitySetComponentsWithTagEnabled(ctx.my_player.entity, "health_bar", false)
    EntitySetComponentsWithTagEnabled(ctx.my_player.entity, "health_bar_back", false)
end

local function allow_notplayer_perk(perk_id)
    local ignored_perks = {
        GAMBLE = true,
        PERKS_LOTTERY = true,
        MEGA_BEAM_STONE = true,
        TELEKINESIS = true,
        ALWAYS_CAST = true,
        EXTRA_SLOTS = true,
        EXTRA_PERK = true,
        FASTER_WANDS = true,
        EXTRA_MANA = true,
        RESPAWN = true,
        ESSENCE_LASER = true,
        ESSENCE_FIRE = true,
        ESSENCE_WATER = true,
        LUKKI_MINION = true,
        CONTACT_DAMAGE = true,
        HEARTS_MORE_EXTRA_HP = true,
        REVENGE_RATS = true,
        FOOD_CLOCK = true, -- TODO, should carry over satiation buff
        EXTRA_SHOP_ITEM = true,
        GENOME_MORE_LOVE = true,
        GENOME_MORE_HATRED = true,
        GLOBAL_GORE = true,
    }
    return not ignored_perks[perk_id]
end

local function reduce_hp()
    local p = 100 - (ctx.proxy_opt.health_lost_on_revive or 0)
    if p ~= 100 then
        if ctx.proxy_opt.global_hp_loss then
            rpc.loss_hp()
        end
        local hp, max_hp = util.get_ent_health(ctx.my_player.entity)
        util.set_ent_health(ctx.my_player.entity, { (hp * p) / 100, (max_hp * p) / 100 })
    end
end

rpc.opts_everywhere()
rpc.opts_reliable()
function rpc.show_death_message(untranslated_message, source_player)
    local message = "unknown"
    if untranslated_message ~= nil then
        message = GameTextGetTranslatedOrNot(untranslated_message)
    end
    if source_player ~= nil then
        message = message .. " from " .. source_player
    end

    local dead_nickname = ctx.rpc_player_data.name
    local full_msg = dead_nickname .. " died: " .. message
    GamePrint(full_msg)
end

local function show_death_message()
    local current_frame = GameGetFrameNum()
    -- Check if message is recent enough
    if current_frame - last_damage_info[1] < 60 then
        local message = last_damage_info[2]
        local source
        local source_ent = last_damage_info[3]
        local maybe_player = player_fns.get_player_data_by_local_entity_id(source_ent)
        if maybe_player ~= nil then
            source = maybe_player.name
        end
        rpc.show_death_message(message, source)
    else
        rpc.show_death_message(nil, nil)
    end
end

local function reset_cast_state_if_has_any_other_item(player_data)
    local inventory2Comp = EntityGetFirstComponentIncludingDisabled(player_data.entity, "Inventory2Component")
    if inventory2Comp == nil then
        return
    end
    local mActiveItem = ComponentGetValue2(inventory2Comp, "mActiveItem")

    for k, item in ipairs(inventory_helper.get_inventory_items(player_data, "inventory_quick") or {}) do
        if item ~= mActiveItem then
            np.SetActiveHeldEntity(player_data.entity, item)
            np.SetActiveHeldEntity(player_data.entity, mActiveItem)
            break
        end
    end
end

local function fake_polymorph_into_entity(entity_path)
    local player_entity = ctx.my_player.entity
    if not local_valid(player_entity) then return nil end
    local gold = death_wallet.get(player_entity)
    local x, y = EntityGetTransform(player_entity)
    -- Carried teammates are real player entities, not inventory loot. Free
    -- every heart before serializing/destroying their dying carrier.
    statue_transport.drop_carried(player_entity,ctx.my_id)
    local notplayer = EntityLoad(entity_path,x,y)
    if not local_valid(notplayer) then return nil end
    local transfer
    if not ctx.proxy_opt.no_notplayer then
        -- Move both real inventories before serializing the empty body.
        -- The ghost can cast, spend charges and drop items before revival.
        transfer=ghost_inventory.begin(player_entity,notplayer,false,death_wands)
        if not transfer then return nil end
    end
    local function abort()
        if transfer then ghost_inventory.abort(transfer,death_wands)
        else death_wands.safe_destroy(notplayer) end
    end
    -- Archive before replacing the native player pointer. If the engine
    -- already destroyed the body, do not switch to a heart with no backup.
    local ok,encoded=pcall(function()
        return tostring(base64.encode(util.serialize_entity(player_entity)))
    end)
    if not ok or encoded=="" or not local_valid(player_entity) then
        abort()
        print("EW death: failed to archive current body; leaving it unswitched")
        return nil
    end
    local cert
    if ctx.proxy_opt.no_notplayer then
        -- Never produce a new unmarked archive that an older restore path
        -- could mistake for a legacy save. The real body is still intact.
        local up=EntityGetFirstComponentIncludingDisabled(player_entity,"ItemPickUpperComponent")
        if up and up~=0 and EntityHasTag(notplayer,"heart_statue") then
            cert=death_escrow.prepare(player_entity,encoded,escrow_scope(),death_wands)
        end
        if not cert then
            abort()
            print("EW death: no inventory proof, retaining original body")
            return nil
        end
    end
    local switched,result=pcall(np.SetPlayerEntity,notplayer)
    if not switched or result==false then
        if cert then death_escrow.clear() end
        abort()
        return nil
    end

    EntityAddTag(notplayer, "ew_notplayer")
    if cert then util.tpcall(owner_status.bind,notplayer,cert) end
    EntityAddTag(notplayer, "polymorphed")
    EntityAddTag(notplayer, "polymorphed_player")
    GlobalsSetValue("ew_local_player_dead",encoded)
    local retired=false
    if ctx.proxy_opt.no_notplayer and EntityHasTag(notplayer,"heart_statue") then
        local matched=cert and death_escrow.matches(cert,death_wands)
        death_wands.retire_originals(player_entity)
        local up=EntityGetFirstComponentIncludingDisabled(player_entity,"ItemPickUpperComponent")
        retired=matched and up and up~=0 and ComponentGetValue2(up,"drop_items_on_death")==false
    end
    EntityKill(player_entity)
    ctx.my_player.entity = notplayer
    death_wallet.set(notplayer,gold)
    if ctx.proxy_opt.no_notplayer then util.tpcall(death_escrow.defer,cert,retired,GameGetFrameNum()) end

    return notplayer,transfer
end

function fake_unpolymorph(hit_x, hit_y, debug_recovery)
    local notplayer = ctx.my_player and ctx.my_player.entity
    local valid=notplayer and notplayer~=0 and EntityGetIsAlive(notplayer)
    if not valid and not debug_recovery then return nil end
    local gold,x,y
    if valid then
        gold=death_wallet.get(notplayer)
        x,y=EntityGetTransform(notplayer)
        -- A living heart's wallet is authoritative. Never substitute an
        -- earlier sampled balance after a purchase/credit.
        if debug_recovery and type(gold)~="number" then return nil end
    else
        gold,x,y=debug_recovery.gold,debug_recovery.x,debug_recovery.y
    end
    if debug_recovery and (type(gold)~="number" or type(x)~="number" or type(y)~="number") then return nil end
    if type(hit_x) == "number" and type(hit_y) == "number" then x,y=hit_x,hit_y end
    local base64_string = tostring(GlobalsGetValue("ew_local_player_dead", ""))
    if base64_string == "" then
        print("EW revive: serialized player missing; keeping heart")
        return nil,"archive"
    end
    local cert,cert_token,decoded
    if debug_recovery and debug_recovery.certified then
        -- Decoding is pure. A corrupt input cannot justify spending the
        -- only ownership proof before native materialization even starts.
        local valid_data,data=pcall(base64.decode,base64_string)
        if not valid_data or type(data)~="string" or #data==0 then return nil,"archive" end
        decoded=data
        cert,cert_token=death_escrow.consume(escrow_scope(),base64_string)
        if not cert then return nil,"proof" end
    elseif ctx.proxy_opt.no_notplayer and valid then
        -- Only a certificate bound to this run, archive and verified retirement
        -- of every original item may reconstruct the complete inventory.
        cert=death_escrow.read(escrow_scope(),base64_string)
        if not cert and death_escrow.required() then return nil,"proof" end
    end
    local ok, player_entity = pcall(function()
        return util.deserialize_entity(decoded or base64.decode(base64_string), x, y)
    end)
    if not ok or not player_entity or player_entity == 0 or not EntityGetIsAlive(player_entity) then
        print("EW revive: native restore failed; keeping archive")
        return nil,"native"
    end
    local active_wand,had_backup,transfer
    if not ctx.proxy_opt.no_notplayer then
        if ctx.item_claims then ctx.item_claims.park() end
        transfer=ghost_inventory.begin(notplayer,player_entity,true,death_wands)
        if not transfer then return nil end
    else
        local restored,cleaned,reason
        if cert then
            restored,active_wand,cleaned,reason=death_escrow.restore_inventory(player_entity,cert,death_wands)
            had_backup=true
        else
            restored,active_wand,had_backup=death_wands.restore(player_entity)
        end
        if not restored then
            death_wands.safe_destroy(player_entity)
            if cert_token and not death_escrow.defer_rollback(cert,cert_token,player_entity,GameGetFrameNum()) then
                return nil,"uncertain"
            end
            return nil,reason or "invalid"
        end
    end
    if cert_token then
        local ok,cleared=pcall(death_wallet.set,player_entity,0)
        if not ok or not cleared then
            death_wands.safe_destroy(player_entity)
            if not death_escrow.defer_rollback(cert,cert_token,player_entity,GameGetFrameNum()) then
                return nil,"uncertain"
            end
            return nil,"wallet"
        end
    end
    local switched,why = pcall(np.SetPlayerEntity,player_entity)
    if not switched or why==false then
        if transfer then ghost_inventory.abort(transfer,death_wands)
        else death_wands.safe_destroy(player_entity) end
        -- If native switching throws, ownership may have changed before the
        -- exception; do not reopen this consumed transaction speculatively.
        print("EW revive: player switch failed; keeping heart: " .. tostring(why))
        return nil,"uncertain"
    end
    death_wallet.set(player_entity,gold)
    if valid then
        local carrier = EntityGetRootEntity(notplayer)
        statue_transport.release(notplayer, carrier ~= notplayer and carrier or nil, ctx.my_id)
        local parent=EntityGetParent(notplayer)
        if parent and parent ~= 0 then EntityRemoveFromParent(notplayer) end
        statue_transport.forget(notplayer)
        -- Do not destroy ghost equipment until the original body is restored.
        if GameHasFlagRun("ew_foxy_timeout_ghost") then timed_ghost.remove_wand(notplayer) end
        EntityKill(notplayer)
    elseif notplayer and notplayer~=0 then
        statue_transport.forget(notplayer)
    end
    ctx.my_player.entity = player_entity
    if transfer then ghost_inventory.finish(transfer) end
    if had_backup then
        if cert then death_escrow.rebind(player_entity) else death_wands.rebind(player_entity) end
        local inv=EntityGetFirstComponentIncludingDisabled(player_entity,"Inventory2Component")
        if active_wand and EntityGetIsAlive(active_wand) and EntityGetRootEntity(active_wand)==player_entity then
            util.tpcall(np.SetActiveHeldEntity,player_entity,active_wand,false,false)
        elseif inv and inv~=0 then
            local old=ComponentGetValue2(inv,"mActiveItem")
            if old and old~=0 and (not EntityGetIsAlive(old) or EntityGetRootEntity(old)~=player_entity) then
                util.tpcall(np.SetActiveHeldEntity,player_entity,0,false,false)
            end
        end
        if inv and inv~=0 then ComponentSetValue2(inv,"mForceRefresh",true) end
        death_wands.clear()
    end

    GlobalsSetValue("ew_local_player_dead","")
    death_escrow.clear()
    return player_entity
end

local function heart_entity_path()
    if ctx.proxy_opt.local_health_alternate_dont_run then
        return "mods/quant.ew/files/system/heart_statue/heart_statue.xml"
    end
    return "mods/quant.ew/files/system/heart_statue/heart_statue_running.xml"
end

local function no_notplayer()
    reset_ghost_timer()
    ctx.my_player.heart_statue_running_data=nil
    GameRemoveFlagRun("ew_flag_heart_picked_up")
    GameRemoveFlagRun("ew_foxy_timeout_ghost")
    if not death_wands.capture(ctx.my_player.entity) then
        GameRemoveFlagRun("ew_flag_notplayer_active")
        return
    end
    timed_ghost.capture(ctx.my_player.entity)
    local ent = fake_polymorph_into_entity(heart_entity_path())
    if not ent then
        if local_valid(ctx.my_player.entity) then GameRemoveFlagRun("ew_flag_notplayer_active") end
        return
    end
    polymorph.switch_entity(ent)
    live_checkpoint:invalidate()
    debug_episode()
end

-- Only the owner performs player-entity replacement; the ordinary reliable
-- polymorph RPC propagates it to every peer (including a Windows host).
-- Unlike fake_polymorph_into_entity, this intentionally never overwrites the
-- original serialized player while dead.
local function replace_dead_form(old,new,ghost)
    if not new or new==0 or not EntityGetIsAlive(new) then return false end
    local gold=death_wallet.get(old)
    local switched,why=pcall(np.SetPlayerEntity,new)
    if not switched or why==false then
        timed_ghost.remove_wand(new)
        EntityKill(new)
        print("EW timed ghost: switch failed, keeping heart: "..tostring(why))
        return false
    end
    death_wallet.set(new,gold)
    revive_rules.disarm(old)
    statue_transport.forget(old)
    EntityKill(old)
    ctx.my_player.entity=new
    ctx.my_player.heart_statue_running_data=nil
    reset_ghost_timer()
    GameRemoveFlagRun("ew_flag_heart_picked_up")
    if ghost then GameAddFlagRun("ew_foxy_timeout_ghost") else GameRemoveFlagRun("ew_foxy_timeout_ghost") end
    polymorph.switch_entity(new,ghost)
    if ghost then
        local damage=EntityGetFirstComponentIncludingDisabled(new,"DamageModelComponent")
        if damage and ctx.proxy_opt.physics_damage then ComponentSetValue2(damage,"physics_objects_damage",true) end
        util.tpcall(do_switch_effect,false)
        util.tpcall(remove_healthbar_locally)
        util.tpcall(rpc.add_nickname_change_cursor)
        util.tpcall(cos.set_cosmetics_locally,ctx.my_id)
        util.tpcall(LoadGameEffectEntityTo,new,"mods/quant.ew/files/system/spectate/no_tinker.xml")
    end
    return true
end


local function update_ghost_timer(player_ent)
    local eligible=ctx.proxy_opt.no_notplayer and not ctx.proxy_opt.perma_death and not ctx.proxy_opt.pvp
        and not ctx.run_ended and GameHasFlagRun("ew_flag_notplayer_active")
        and EntityGetIsAlive(player_ent) and EntityHasTag(player_ent,"heart_statue")
        and not GameHasFlagRun("ending_game_completed")
    if not eligible then
        if (ghost_timer or ghost_resume_pending) and not ctx.run_ended and ctx.proxy_opt.no_notplayer
            and not ctx.proxy_opt.perma_death and not ctx.proxy_opt.pvp
            and GameHasFlagRun("ew_flag_notplayer_active") and not GameHasFlagRun("ew_foxy_timeout_ghost")
            and not GameHasFlagRun("ending_game_completed") then
            pause_missing_heart()
            return
        end
        if ghost_timer or ghost_resume_pending then reset_ghost_timer() end
        return
    end
    if (not ctx.is_host and ctx.proxy_opt.foxy_recovering) or ctx.recovery_guard_active then
        pause_ghost_timer()
        if not ctx.proxy_opt.heart_no_ghost then
            ghost_resume_pending=true
            account_recovery(timed_ghost.now(),true)
        end
        return false,false,nil,true
    end
    if blocked_at then account_recovery(timed_ghost.now(),false) end
    local held=not timed_ghost.is_unheld_heart(player_ent)
    if not held and statue_transport.was_carried_by then
        for peer_id,p in pairs(ctx.players) do
            if not p.dc and p.entity and p.entity~=0 and EntityGetIsAlive(p.entity)
                and not EntityHasTag(p.entity,"ew_notplayer") and not EntityHasTag(p.entity,"heart_statue")
                and statue_transport.was_carried_by(player_ent,peer_id) then held=true; break end
        end
    end
    local pending=revive_rules.awaiting_revival and revive_rules.awaiting_revival(player_ent)
    if pending and not held and not ctx.proxy_opt.heart_no_ghost then
        pause_ghost_timer()
        last_sample=nil
        return false,true
    end
    if held or ctx.proxy_opt.heart_no_ghost then
        if ghost_timer or ghost_resume_pending then reset_ghost_timer() end
        return held,pending
    end
    -- The serialized body can be large. Check on entry and again before
    -- replacing the heart, rather than copying the entire save every frame.
    -- New deaths and pickups explicitly reset the timer. An ID replacement
    -- within one archive must carry forward the same monotonic deadline.
    if ghost_timer then ghost_timer.item=player_ent end
    if not ghost_timer and GlobalsGetValue("ew_local_player_dead","")=="" then return end
    local now=timed_ghost.now()
    last_sample=now
    if ghost_resume_pending then
        ghost_timer=timed_ghost.resume(now,player_ent,GlobalsGetValue(ghost_elapsed_key,"0"))
    end
    ghost_resume_pending=nil
    local due
    ghost_timer,due=timed_ghost.step(ghost_timer,now,player_ent,true,false,false)
    local elapsed=math.max(0,now-ghost_timer.since)
    ghost_last_elapsed=elapsed
    save_ghost_elapsed(elapsed,false)
    if not due then return false,false,math.ceil((timed_ghost.timeout-elapsed)/60) end
    if ctx.foxy_heart_transition_ready and not ctx.foxy_heart_transition_ready(player_ent) then
        if terrain_wait_item~=player_ent then
            print("Foxy EW: ghost timer elapsed, waiting for loaded terrain")
            terrain_wait_item=player_ent
        end
        return false,false,0,false,true
    end
    terrain_wait_item=nil
    if GlobalsGetValue("ew_local_player_dead","")=="" then
        reset_ghost_timer()
        return
    end
    local new=timed_ghost.make_ghost(player_ent)
    if replace_dead_form(player_ent,new,true) then
        GamePrint(GameTextGetTranslatedOrNot("$current_language")=="русский"
            and "Сердце осталось без помощи: появился призрак!" or "Uncarried heart became a ghost!")
    elseif ghost_timer then
        -- Keep the statue and retry in 10 seconds if entity creation failed.
        ghost_last_elapsed=timed_ghost.timeout-600
        ghost_timer.since=timed_ghost.now()-ghost_last_elapsed
        save_ghost_elapsed(ghost_last_elapsed,true)
    end
end

rpc.opts_everywhere()
function rpc.spawn_ragdoll(x, y)
    LoadRagdoll("mods/quant.ew/files/system/player/tmp/" .. ctx.rpc_peer_id .. "_ragdoll.txt", x, y)
end

local function player_died()
    if ctx.my_player.entity == nil then
        return
    end
    if ctx.item_claims then ctx.item_claims.park() end
    if util.is_world_state_entity_like(ctx.my_player.entity) then
        util.log("Err: Current player is world state like.")
        return
    end

    -- Don't show "run ended" as reason of death
    if not ctx.run_ended then
        show_death_message()
    end

    if ctx.proxy_opt.pvp then
        local x, y = EntityGetTransform(ctx.my_player.entity)
        rpc.spawn_ragdoll(x, y)
        remove_stuff(ctx.my_player.entity)
        pvp.move_next_hm(true)
        return
    end

    debug_death_token=nil
    debug_last_body=nil
    -- This is a new death, never reuse the previous serialized corpse.
    GlobalsSetValue("ew_local_player_dead","")
    death_escrow.clear()
    GameAddFlagRun("ew_flag_notplayer_active")
    if ctx.proxy_opt.no_notplayer then
        no_notplayer()
        return
    end
    if ctx.proxy_opt.perma_death then
        local x, y = EntityGetTransform(ctx.my_player.entity)
        for _, ent in ipairs(GameGetAllInventoryItems(ctx.my_player.entity) or {}) do
            if EntityHasTag(ent, "this_is_sampo") then
                EntityLoad("data/entities/animals/boss_centipede/sampo.xml", x, y)
            end
        end
        remove_inventory()
        local ent = LoadGameEffectEntityTo(
            ctx.my_player.entity,
            "mods/quant.ew/files/system/local_health/notplayer/cessation.xml"
        )
        EntityAddTag(ent + 1, "ew_notplayer")
        polymorph.switch_entity(ent + 1)
        GameAddFlagRun("msg_gods_looking")
        GameAddFlagRun("msg_gods_looking2")
        rpc.spawn_ragdoll(x, y)
        return
    end
    local gold = get_gold()

    remove_homing(false)
    -- Inventory is transferred transactionally during the body switch.
    local perk_data = perk_fns.get_my_perks()
    local _, max_hp = util.get_ent_health(ctx.my_player.entity)
    local cap = util.get_ent_health_cap(ctx.my_player.entity)

    local notplayer,transfer = fake_polymorph_into_entity("mods/quant.ew/files/system/local_health/notplayer/notplayer.xml")
    if not notplayer then
        if local_valid(ctx.my_player.entity) then
            GameRemoveFlagRun("ew_flag_notplayer_active")
        end
        return
    end
    ctx.my_player.entity = notplayer

    if ctx.proxy_opt.physics_damage then
        local damage = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "DamageModelComponent")
        ComponentSetValue2(damage, "physics_objects_damage", true)
    end
    do_switch_effect(false)
    EntitySetName(ctx.my_player.entity, ctx.my_id .. "?")
    util.set_ent_health(ctx.my_player.entity, { max_hp, max_hp })
    util.set_ent_health_cap(ctx.my_player.entity, cap)
    local iron = LoadGameEffectEntityTo(
        ctx.my_player.entity,
        "mods/quant.ew/files/system/local_health/notplayer/iron_stomach.xml"
    )
    EntityAddTag(iron, "kill_on_revive")
    LoadGameEffectEntityTo(ctx.my_player.entity, "mods/quant.ew/files/system/spectate/no_tinker.xml")
    cos.set_cosmetics_locally(ctx.my_id)

    local inv = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "Inventory2Component")
    if inv ~= nil then
        ComponentSetValue2(inv, "mItemHolstered", false)
        ComponentSetValue2(inv, "mActualActiveItem", 0)
        ComponentSetValue2(inv, "mActiveItem", 0)
        local quick
        for _, child in ipairs(EntityGetAllChildren(ctx.my_player.entity) or {}) do
            if EntityGetName(child) == "inventory_quick" then
                quick = child
                break
            end
        end
        for _, child in ipairs(EntityGetAllChildren(quick) or {}) do
            EntitySetComponentsWithTagEnabled(child, "enabled_in_hand", false)
            EntitySetComponentsWithTagEnabled(child, "enabled_in_world", false)
            EntitySetComponentsWithTagEnabled(child, "enabled_in_inventory", true)
        end
    end

    ghost_inventory.finish(transfer)
    polymorph.switch_entity(notplayer, true)

    remove_healthbar_locally()
    for _, child in ipairs(EntityGetAllChildren(ctx.my_player.entity) or {}) do
        if EntityGetName(child) == "cursor" or EntityGetName(child) == "notcursor" then
            EntitySetComponentIsEnabled(
                child,
                EntityGetFirstComponentIncludingDisabled(child, "SpriteComponent"),
                false
            )
        end
    end
    reset_cast_state_if_has_any_other_item(ctx.my_player)
    perk_fns.update_perks_for_entity(perk_data, ctx.my_player.entity, allow_notplayer_perk)
    util.set_ent_health(ctx.my_player.entity, { max_hp, max_hp })
    util.set_ent_health_cap(ctx.my_player.entity, cap)
    rpc.add_nickname_change_cursor()
    set_gold(gold)
end

local ending = false
local function do_game_over(message)
    if ending or ctx.run_ended then return end
    ending = true
    net.proxy_notify_game_over()
    GameRemoveFlagRun("ew_flag_notplayer_active")
    set_camera_free(true, ctx.my_player.entity)

    if not ctx.proxy_opt.perma_death then
        if not GameHasFlagRun("ending_game_completed") then
            for peer_id, data in pairs(ctx.players) do
                if peer_id ~= ctx.my_id and #(EntityGetAllChildren(data.entity) or {}) ~= 0 then
                    local x, y = EntityGetTransform(data.entity)
                    LoadRagdoll("mods/quant.ew/files/system/player/tmp/" .. peer_id .. "_ragdoll.txt", x, y)
                end
            end
        end
    end
    async(function()
        print("Performing do_game_over...")
        if #(EntityGetAllChildren(ctx.my_player.entity) or {}) ~= 0 then
            local ent = end_poly_effect(ctx.my_player.entity)
            if ent ~= nil then
                polymorph.switch_entity(ent)
                wait(1)
                if ctx.my_player.entity ~= nil and EntityGetIsAlive(ctx.my_player.entity) then
                    local damage_model = EntityGetFirstComponent(ctx.my_player.entity, "DamageModelComponent")
                    if damage_model ~= nil then
                        ComponentSetValue2(damage_model, "wait_for_kill_flag_on_death", false)
                        ComponentSetValue2(damage_model, "ui_report_damage", false)
                        ComponentSetValue2(damage_model, "hp", 2 ^ -38)
                        EntityInflictDamage(
                            ctx.my_player.entity,
                            1000000,
                            "DAMAGE_CURSE",
                            message,
                            "NONE",
                            0,
                            0,
                            GameGetWorldStateEntity()
                        )
                    end
                end
            end
        end
        if ctx.run_ended then return end
        ctx.run_ended = true
        print("Running - GameTriggerGameOver")
        GameTriggerGameOver()
        for _, data in pairs(ctx.players) do
            EntityKill(data.entity)
        end
    end)
end

function module.on_local_player_spawn(my_player)
    util.tpcall(owner_status.restore_flag,ctx,death_escrow,escrow_scope())
    party_end.spawn()
    if not owner_status.heart(my_player.entity) or GameHasFlagRun("ew_flag_notplayer_active") then
        load_ghost_timer(my_player.entity)
    end
    local damage_model = EntityGetFirstComponentIncludingDisabled(my_player.entity, "DamageModelComponent")
    if damage_model ~= nil then
        ComponentSetValue2(damage_model, "wait_for_kill_flag_on_death", true)
    end
    ctx.my_player.status = { is_alive = not GameHasFlagRun("ew_flag_notplayer_active")
        and not owner_status.heart(my_player.entity) }

    util.ensure_component_present(my_player.entity, "LuaComponent", "ew_player_damage", {
        script_damage_received = "mods/quant.ew/files/system/local_health/grab_damage_message.lua",
    })
end

local first = true

local rescue_gui=GuiCreate()
local function debug_restore()
    if not debug_allowed() or not debug_is_dead() then return false end
    local old=ctx.my_player.entity
    if not ctx.proxy_opt.no_notplayer then
        -- The ordinary spectral mode's living inventory is authoritative.
        -- Its established restore routine transfers that inventory and wallet.
        if not old or old==0 or not EntityGetIsAlive(old) then return false end
        ctx.cap.health.on_poly_death()
        return not GameHasFlagRun("ew_flag_notplayer_active")
    end
    local ent,reason
    if escrow_recovery then
        if local_valid(old) then return false end
        ent,reason=fake_unpolymorph(nil,nil,{x=escrow_recovery.x,y=escrow_recovery.y,gold=0,certified=true})
        if not ent then return false,reason end
        escrow_recovery=nil
        if old and old~=0 then revive_rules.disarm(old) end
    elseif emergency_record then
        if local_valid(old) then return false end
        ent=emergency_body.restore(emergency_record,death_wands,death_wallet)
        if not ent then return false end
        ctx.my_player.entity=ent
        emergency_record=nil
        -- Discard unrelated historic backups; never revive that old body.
        GlobalsSetValue("ew_local_player_dead","")
        death_wands.clear()
        death_escrow.clear()
        if old and old~=0 then statue_transport.forget(old); revive_rules.disarm(old) end
    else
        if not local_valid(old) then return false,"missing" end
        if not debug_last_body then return false,"wallet" end
        ent,reason=fake_unpolymorph(nil,nil,debug_last_body)
        if not ent then return false,reason end
        -- Leave an ordinary in-flight attempt intact on a failed rescue.
        -- After the owner has switched successfully, release its reservation.
        revive_rules.disarm(old)
    end
    GameRemoveFlagRun("ew_flag_notplayer_active")
    GameRemoveFlagRun("ew_flag_heart_picked_up")
    GameRemoveFlagRun("ew_foxy_timeout_ghost")
    reset_ghost_timer()
    ctx.my_player.heart_statue_running_data=nil
    first=false
    local controls=EntityGetFirstComponentIncludingDisabled(ent,"ControlsComponent")
    if controls and controls~=0 then ComponentSetValue2(controls,"enabled",not ctx.is_texting) end
    local damage=EntityGetFirstComponentIncludingDisabled(ent,"DamageModelComponent")
    if damage and damage~=0 then
        local hp,max_hp=ComponentGetValue2(damage,"hp"),ComponentGetValue2(damage,"max_hp")
        if type(hp)=="number" and hp<=0 and type(max_hp)=="number" and max_hp>0 then
            ComponentSetValue2(damage,"hp",math.max(max_hp*0.15,math.min(0.4,max_hp)))
        end
    end
    util.tpcall(polymorph.switch_entity,ent)
    util.tpcall(remove_stuff,ent)
    util.tpcall(spectate.disable_throwing,false,ent)
    if spectate.reset_camera then util.tpcall(spectate.reset_camera) end
    util.tpcall(rpc.revive_message)
    -- Debug recovery is not a gameplay revival: no heart/plus or HP penalty.
    return true
end
local function debug_tick()
    local token=debug_episode()
    if debug_controller.watch then
        local issue=debug_controller:postcheck(ctx,net,GameGetFrameNum(),token~="")
        if token=="" and debug_reason~="conflict" then
            debug_reason=issue
            if issue and ctx.is_host and debug_controller.local_issue~=issue then
                rescue_panel:notice(ctx.my_id,issue,debug_controller.now())
            end
        end
        debug_controller.local_issue=issue
    end
    local form=debug_form(token)
    debug_controller:announce(ctx,net,debug_rpc.episode,token,GameGetFrameNum(),form,debug_reason,party_end.scope)
    local completed,success,stamp,reason=debug_controller:run(token,debug_allowed() and debug_is_dead(),
        debug_restore,ctx,net,net.rpc_report and form or nil)
    if completed then
        if success then
            debug_episode()
            debug_controller:announce(ctx,net,debug_rpc.episode,"",GameGetFrameNum(),"alive",nil,party_end.scope)
        elseif completed==token and reason~="expired" and reason~="changed" then
            debug_reason=reason
        end
        debug_controller:send(net,ctx.host_id,debug_rpc.result,completed,success,stamp,reason,party_end.scope())
    end
end
local function send_rescue(row)
    local peer=row.peer
    local stamp=row.stamp
    debug_pending[peer]={token=row.token,stamp=stamp,expires=debug_controller.now()+12}
    if not debug_controller:send(net,peer,debug_rpc.rescue,peer,row.token,stamp,net.rpc_report and row.form or nil,party_end.scope()) then
        debug_pending[peer]=nil
        rescue_panel:notice(peer,"recovering",debug_controller.now())
    end
end
function module.on_world_update_post()
    if not ctx.is_host or not debug_allowed() or not ctx.my_player or ctx.is_inventory_open or ctx.is_texting then
        rescue_panel:cancel()
        return
    end
    rescue_panel:begin(rescue_gui,ctx)
    if not rescue_panel.open and not next(debug_pending) then return end
    local now=debug_controller.now()
    local rows={}
    local waiting=debug_policy.waiting(ctx,net)
    for peer,player in pairs(ctx.players) do
        local pending=debug_pending[peer]
        if pending and now>=pending.expires then
            -- Enable a new confirmation without losing a late authenticated
            -- response. A new request replaces this record immediately.
            if not pending.timed_out then
                pending.timed_out=true
                rescue_panel:notice(peer,"timeout",now)
            end
            if now>=pending.expires+30 then debug_pending[peer]=nil end
            pending=nil
        end
        if rescue_panel.open then
            local rec=debug_remote[peer]
            if peer==ctx.my_id then
                rec={token=debug_death_token or "",form=debug_form(debug_death_token),reason=debug_reason}
            end
            local row={peer=peer,name=player.name or peer,pending=pending,token=rec and rec.token or "",
                form=rec and rec.form or "unknown",stamp=rec and rec.stamp,reason=rec and rec.reason}
            owner_status.row(row,player,rec,now,waiting or (ctx.foxy_await_welcome and ctx.foxy_await_welcome[peer]))
            rows[#rows+1]=row
        end
    end
    if rescue_panel.open then
        table.sort(rows,function(a,b)
            if (a.token=="")~=(b.token=="") then return b.token=="" end
            return tostring(a.peer)<tostring(b.peer)
        end)
    end
    rescue_panel:draw(rescue_gui,ctx,rows,now,send_rescue)
end

local gui = GuiCreate()

local wait_f = 0

local last_hp, last_max_hp, status_owner
local refresh_status, reset_status = dofile_once("mods/quant.ew/files/core/state_refresh.lua").new(17)
function module.on_peer_leave(peer)
    party_end.left(peer)
    debug_remote[peer],debug_pending[peer]=nil,nil
    rescue_panel:cancel(peer)
    if peer==ctx.host_id then debug_controller:leave() end
end

function module.on_peer_welcome(peer)
    party_end.cancel()
    if peer==ctx.host_id then debug_controller:leave() end
    if ctx.is_host and peer~=ctx.my_id then
        debug_remote[peer],debug_pending[peer]=nil,nil
        rescue_panel:cancel(peer)
    end
    reset_status()
    status_owner=nil
end

local last_active

-- only check via parent, if entity is too deep this returns false
-- assumes that inventory quick always named `inventory_quick`
local function is_entity_in_quick_inventory(entity)
    local parent = EntityGetParent(entity)
    if parent == nil then
        return false
    end
    local name = EntityGetName(parent)
    if name ~= "inventory_quick" then
        return false
    end
    return true
end

function module.on_world_update()
    local now=GameGetFrameNum()
    if death_escrow.pending() then
        util.tpcall(death_escrow.verify_retirement,now,escrow_scope(),GameHasFlagRun("ew_flag_notplayer_active"))
    end
    local current=ctx.my_player and ctx.my_player.entity
    if death_escrow.rollback_pending and death_escrow.rollback_pending() then
        local reopened=death_escrow.verify_rollback(now,escrow_scope(),GameHasFlagRun("ew_flag_notplayer_active"),current)
        if not reopened then debug_reason="uncertain" end
        debug_controller:forget()
    end
    if debug_allowed() and ctx.proxy_opt.no_notplayer then
        if local_valid(current) then
            missing_since=nil
            checked_missing=nil
            if not GameHasFlagRun("ew_flag_notplayer_active") and not owner_status.heart(current) then
                live_checkpoint:sample(current,now,live_seed())
            end
        elseif ctx.my_player then
            missing_since=missing_since or now
            if now-missing_since>=3 and not emergency_record and not escrow_recovery then
                polymorph.report_lost_body()
                if GameHasFlagRun("ew_flag_notplayer_active") and not checked_missing then
                    checked_missing=true
                    local archive=GlobalsGetValue("ew_local_player_dead","")
                    local rec=death_escrow.read(escrow_scope(),archive)
                    if rec then
                        escrow_recovery={x=debug_last_body and debug_last_body.x or rec.x,y=debug_last_body and debug_last_body.y or rec.y}
                        debug_death_token=nil
                        print("EW: dead body lost; certified inventory available, wallet unproven")
                    elseif debug_last_body and archive~="" then
                        local ok,data=pcall(base64.decode,archive)
                        if ok and type(data)=="string" and #data>0 then
                            emergency_record={data=data,x=debug_last_body.x,y=debug_last_body.y}
                        end
                    end
                end
                if not escrow_recovery and not emergency_record then
                    emergency_record=live_checkpoint:take((current and current~=0) and current or live_checkpoint.entity,now,live_seed())
                end
                if emergency_record then
                    debug_death_token=nil
                    print("EW: abrupt loss; host may explicitly recover body without items/gold")
                end
            end
        end
    end
    debug_tick()
    if not ctx.my_player or not ctx.my_player.entity or ctx.my_player.entity==0
        or not EntityGetIsAlive(ctx.my_player.entity) then
        pause_missing_heart()
        return
    end
    local notplayer_active = GameHasFlagRun("ew_flag_notplayer_active")
    local player_ent = ctx.my_player.entity
    local hp, max_hp = util.get_ent_health(player_ent)
    local status_changed = hp ~= last_hp or max_hp ~= last_max_hp
        or last_active ~= notplayer_active or player_ent ~= status_owner
    local frame = GameGetFrameNum()
    if (status_changed or frame % 17 == 3) and refresh_status(frame, player_ent, not status_changed) then
        last_active = notplayer_active
        last_hp, last_max_hp, status_owner = hp, max_hp, player_ent
        local status = {
            is_alive = not notplayer_active and not owner_status.heart(player_ent),
            hp = hp,
            max_hp = max_hp,
        }
        if status_changed or status.is_alive then party_end.observe() end
        rpc.send_status(status)
    end

    local in_inventory = is_entity_in_quick_inventory(player_ent)
    if in_inventory then
        GameAddFlagRun("ew_flag_heart_picked_up")
    end

    if ctx.proxy_opt.no_notplayer and notplayer_active and EntityHasTag(player_ent,"heart_statue") then
        revive_rules.tick(player_ent, function(hit_x,hit_y)
            local ent_rev,reason = fake_unpolymorph(hit_x,hit_y)
            if not ent_rev then debug_reason=reason; return false end
            GameRemoveFlagRun("ew_flag_notplayer_active")
            GameRemoveFlagRun("ew_flag_heart_picked_up")
            reset_ghost_timer()
            first = false
            -- Never use the now-dead statue for the remainder of this frame.
            player_ent,notplayer_active=ent_rev,false
            util.tpcall(polymorph.switch_entity,ent_rev)
            util.tpcall(remove_stuff, ent_rev)
            util.tpcall(spectate.disable_throwing, false, ent_rev)
            util.tpcall(reduce_hp)
            return true
        end)
    end
    local heart_held,heart_pending,heart_seconds,heart_paused,terrain_wait=update_ghost_timer(player_ent)
    player_ent=ctx.my_player.entity
    revive_rules.draw_spots()

    local hp_new, max_hp_new, has_hp = util.get_ent_health(ctx.my_player.entity)
    if GameHasFlagRun("ew_foxy_timeout_ghost") and has_hp and hp_new <= 0 then
        -- Restore the baseline ghost defeat mechanic; timeout alone never revives.
        ctx.cap.health.on_poly_death()
        return
    end
    if not ctx.my_player.currently_polymorphed and has_hp and hp_new <= 0 then
        -- Restore the player back to small amount of hp.
        local new_hp = 3 * max_hp_new / 20
        if ctx.proxy_opt.no_notplayer then
            new_hp = new_hp * 5
        end
        local final_hp = math.max(new_hp, math.min(2 / 5, max_hp_new))
        util.set_ent_health(ctx.my_player.entity, { final_hp, max_hp_new })
        for _, child in ipairs(EntityGetAllChildren(ctx.my_player.entity) or {}) do
            if EntityHasTag(child, "no_heal_in_meat_biome") then
                local com = EntityGetFirstComponentIncludingDisabled(child, "GameEffectComponent")
                if ComponentGetValue2(com, "no_heal_max_hp_cap") < final_hp then
                    ComponentSetValue2(com, "no_heal_max_hp_cap", final_hp)
                end
            end
        end
        player_died()
    end
    if ctx.proxy_opt.no_notplayer and EntityHasTag(player_ent,"heart_statue") then
        GuiStartFrame(gui)
        local w, h = GuiGetScreenDimensions(gui)
        local note
        local ru=GameTextGetTranslatedOrNot("$current_language")=="русский"
        if debug_reason=="conflict" then
            note=ru and "Статус сердца не подтверждён. Нужна копия сохранения." or "Unconfirmed heart. Check the backup."
        elseif debug_reason=="archive" then
            note=ru and "Нет копии тела. Сохраните текущий мир." or "Body snapshot missing. Back up the save."
        elseif terrain_wait then
            note=ru and "Время вышло. Ждём загрузки земли под сердцем." or "Time is up. Waiting for terrain under the heart."
        elseif heart_paused then
            note=ru and "Восстановление связи. Превращение отложено." or "Reconnecting. Transformation deferred."
        elseif heart_held then
            note=ru and "Пока тебя несут, направляй щит курсором." or "While carried, aim the shield with your cursor."
        elseif heart_pending then
            note=ru and "Ожидаем подтверждение возрождения." or "Waiting for revival confirmation."
        elseif ctx.proxy_opt.heart_no_ghost then
            note=ru and "Бросьте сердце к метке +. Превращения не будет." or "Throw at a + marker. No ghost timer."
        elseif heart_seconds then
            note=ru and ("Бросьте сердце к метке +. Призрак через "..heart_seconds.." с.")
                or ("Throw at a + marker. Ghost in "..heart_seconds.." s.")
        else
            note=ru and "Бросьте сердце к метке +." or "Throw at a + marker."
        end
        local tw, th = GuiGetTextDimensions(gui, note)
        GuiText(gui, w - 2 - tw, h - 1 - th, note)
    end
    if not ctx.proxy_opt.no_notplayer and not ctx.proxy_opt.perma_death and notplayer_active and hp_new <= 0 then
        if wait_f == 0 then
            wait_f = 5
        elseif wait_f == 1 then
            ctx.cap.health.on_poly_death()
        else
            wait_f = wait_f - 1
        end
    else
        wait_f = 0
    end
end

-- Do not lose the game on partial restoration or stale remote statuses.
function module.on_world_update_host()
    party_end.tick(rpc.trigger_game_over)
end

-- The engine keeps the same local entity across a warm NG+ boundary.
-- Only its acknowledged map hook may replace a previously bound scope.
function module.on_biome_ready()
    debug_remote,debug_pending={},{}
    debug_controller:leave()
    rescue_panel:cancel()
    party_end.spawn()
end

function module.on_new_player_seen(playerdata)
    party_end.new_peer(playerdata)
end

function module.on_client_spawned(peer_id, playerdata)
    party_end.cancel()
    if not playerdata or not playerdata.entity or playerdata.entity==0 or not EntityGetIsAlive(playerdata.entity) then return end
    playerdata.status = { is_alive = not owner_status.heart(playerdata.entity)
        and not EntityHasTag(playerdata.entity,"ew_notplayer") }
    EntityAddComponent2(
        playerdata.entity,
        "LuaComponent",
        { script_damage_received = "mods/quant.ew/files/system/damage/cbs/send_damage_to_client.lua" }
    )
    EntityAddComponent2(playerdata.entity, "LuaComponent", {
        _tags = "ew_immortal",
        script_damage_about_to_be_received = "mods/quant.ew/files/system/local_health/immortal.lua",
    })
    local damage_model = EntityGetFirstComponentIncludingDisabled(playerdata.entity, "DamageModelComponent")
    if damage_model and damage_model~=0 then
        ComponentSetValue2(damage_model, "wait_for_kill_flag_on_death", true)
        ComponentSetValue2(damage_model, "physics_objects_damage", false)
    end
end

function module.on_client_polymorphed(peer_id, playerdata)
    party_end.cancel()
    if not playerdata or not playerdata.entity or playerdata.entity==0 or not EntityGetIsAlive(playerdata.entity) then return end
    if owner_status.heart(playerdata.entity) then
        playerdata.status=playerdata.status or {}
        playerdata.status.is_alive=false
    end
    EntityAddComponent2(
        playerdata.entity,
        "LuaComponent",
        { script_damage_received = "mods/quant.ew/files/system/damage/cbs/send_damage_to_client.lua" }
    )
    EntityAddComponent2(playerdata.entity, "LuaComponent", {
        _tags = "ew_immortal",
        script_damage_about_to_be_received = "mods/quant.ew/files/system/local_health/immortal.lua",
    })
    local damage_model = EntityGetFirstComponentIncludingDisabled(playerdata.entity, "DamageModelComponent")
    if damage_model and damage_model~=0 then
        ComponentSetValue2(damage_model, "wait_for_kill_flag_on_death", true)
    end
end

--[[function module.health()
end

function module.max_health()
end

function module.set_health(hp)
end

function module.set_max_health(hp)
end

function module.inflict_damage(dmg)
    local hp = module.health()
    module.set_health(math.min(math.max(hp-dmg, 0), module.max_health()))
end]]

rpc.opts_reliable()
function rpc.reset_nick()
    nickname.add_label(ctx.rpc_player_data.entity, ctx.rpc_player_data.name, "data/fonts/font_pixel_white.xml", 0.75)
end

rpc.opts_reliable()
function rpc.loss_hp()
    local p = 100 - (ctx.proxy_opt.health_lost_on_revive or 0)
    local hp, max_hp = util.get_ent_health(ctx.my_player.entity)
    util.set_ent_health(ctx.my_player.entity, { (hp * p) / 100, (max_hp * p) / 100 })
end

rpc.opts_everywhere()
function rpc.revive_message()
    local dead_nickname = ctx.rpc_player_data.name
    local full_msg = dead_nickname .. " revived"
    GamePrint(full_msg)
end

-- Provides health capability
ctx.cap.health = {
    --health = module.health,
    --max_health = module.max_health,
    --set_health = module.set_health,
    --set_max_health = module.set_max_health,
    --inflict_damage = module.inflict_damage,
    do_game_over = function(message)
        if ctx.is_host then rpc.trigger_game_over(message, party_end.scope(), "explicit") end
    end,
    on_poly_death = function()
        local notplayer_active = GameHasFlagRun("ew_flag_notplayer_active")
        if notplayer_active then
            if GameHasFlagRun("ending_game_completed") and not GameHasFlagRun("ew_kill_player") then
                return
            end
            local timed = GameHasFlagRun("ew_foxy_timeout_ghost")
            if GameGetFrameNum()<ghost_revive_retry then return end
            if ctx.proxy_opt.no_notplayer and not timed then
                polymorph.switch_entity(end_poly_effect(ctx.my_player.entity))
                async(function()
                    wait(1)
                    player_died()
                end)
                return
            end
            local gold = not timed and get_gold() or nil
            remove_homing(true)
            -- Timed ghosts use non-loot copies of the original death wands.
            -- Restore that original serialized body without writing copies into it.
            local player_entity,reason = fake_unpolymorph()
            if not player_entity then
                debug_reason=reason
                ghost_revive_retry=GameGetFrameNum()+60
                return
            end
            rpc.revive_message()
            GameRemoveFlagRun("ew_flag_notplayer_active")
            if timed then
                GameRemoveFlagRun("ew_foxy_timeout_ghost")
                GameRemoveFlagRun("ew_flag_heart_picked_up")
                reset_ghost_timer()
                ctx.my_player.heart_statue_running_data=nil
            end
            remove_homing(true)
            remove_stuff()
            local controls = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "ControlsComponent")
            if controls ~= nil then
                ComponentSetValue2(controls, "enabled", true)
            end
            for _, child in ipairs(EntityGetAllChildren(ctx.my_player.entity) or {}) do
                for _, lua in ipairs(EntityGetComponentIncludingDisabled(child, "LuaComponent") or {}) do
                    if
                        ComponentGetValue2(lua, "script_source_file") == "data/scripts/status_effects/hearty_end.lua"
                    then
                        ComponentSetValue2(lua, "execute_on_removed", false)
                    end
                end
            end
            if GameHasFlagRun("ew_kill_player") then
                GameRemoveFlagRun("ew_kill_player")
                polymorph.switch_entity(ctx.my_player.entity)
                async(function()
                    wait(1)
                    if GameHasFlagRun("ending_game_completed") then
                        EntityInflictDamage(
                            ctx.my_player.entity,
                            -1000000,
                            "DAMAGE_HEALING",
                            "",
                            "NONE",
                            0,
                            0,
                            GameGetWorldStateEntity()
                        )
                    else
                        local damage = EntityGetFirstComponentIncludingDisabled(ctx.my_player.entity, "DamageModelComponent")
                        if damage and damage ~= 0 then
                            ComponentSetValue2(damage, "ui_report_damage", false)
                            ComponentSetValue2(damage, "hp", 2 ^ -38)
                        end
                        EntityInflictDamage(
                            ctx.my_player.entity,
                            1000000,
                            "DAMAGE_CURSE",
                            "",
                            "NONE",
                            0,
                            0,
                            GameGetWorldStateEntity()
                        )
                    end
                end)
            else
                do_switch_effect(true)
                polymorph.switch_entity(ctx.my_player.entity)
            end
            reduce_hp()
            spectate.disable_throwing(false, ctx.my_player.entity)
            set_gold(gold)
            async(function()
                wait(1)
                rpc.reset_nick()
            end)
        else
            polymorph.switch_entity(end_poly_effect(ctx.my_player.entity))
            async(function()
                wait(1)
                local _, max_hp_new, has_hp = util.get_ent_health(ctx.my_player.entity)
                if not ctx.my_player.currently_polymorphed and has_hp then
                    -- Restore the player back to small amount of hp.
                    local new_hp = 3 * max_hp_new / 20
                    local final_hp = math.max(new_hp, math.min(2 / 5, max_hp_new))
                    util.set_ent_health(ctx.my_player.entity, { final_hp, max_hp_new })
                end
                player_died()
            end)
        end
    end,
}

rpc.opts_reliable()
rpc.opts_everywhere()
function rpc.trigger_game_over(message, scope, token)
    if ctx.rpc_peer_id ~= ctx.host_id or not scope or scope ~= party_end.scope() then return end
    if token ~= "explicit" and not party_end.authorized(ctx.rpc_peer_id, scope, token) then return end
    do_game_over(message)
end

rpc.opts_reliable()
function rpc.melee_damage_client(target_peer, damage, message)
    if ctx.my_player.peer_id == target_peer then
        EntityInflictDamage(ctx.my_player.entity, damage, "DAMAGE_MELEE", message, "NONE", 0, 0, 0)
    end
end
util.add_cross_call("ew_ds_client_damaged", rpc.melee_damage_client)

rpc.opts_everywhere()
rpc.opts_snapshot()
function rpc.send_status(status)
    if EntityGetIsAlive(ctx.rpc_player_data.entity) then
        if status.is_alive~=false and owner_status.heart(ctx.rpc_player_data.entity) then
            local p=ctx.rpc_player_data
            p.status=p.status or {}
            p.status.is_alive=false
            return -- no stale living HP applied to a heart
        end
        if status.is_alive ~= false then party_end.cancel() end
        ctx.rpc_player_data.status = status
        local hp, _, has_hp = util.get_ent_health(ctx.rpc_player_data.entity)
        if hp > status.hp then
            ctx.rpc_player_data.last_hit = GameGetFrameNum()
            EntityInflictDamage(
                ctx.rpc_player_data.entity,
                hp - status.hp,
                "DAMAGE_CURSE",
                "hp update",
                "NONE",
                0,
                0,
                GameGetWorldStateEntity()
            )
        elseif hp < status.hp then
            EntityInflictDamage(
                ctx.rpc_player_data.entity,
                hp - status.hp,
                "DAMAGE_HEALING",
                "hp update",
                "NONE",
                0,
                0,
                GameGetWorldStateEntity()
            )
        end
        util.set_ent_health(ctx.rpc_player_data.entity, { status.hp, status.max_hp })
    end
end

rpc.opts_everywhere()
function rpc.switch_effect(x, y, to_normal_player)
    if to_normal_player then
        EntityLoad("mods/quant.ew/files/system/local_health/entities/magical_symbol_player.xml", x, y)
    else
        EntityLoad("data/entities/particles/image_emitters/magical_symbol_fast.xml", x, y)
    end
end

return module
