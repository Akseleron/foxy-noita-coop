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
local ghost_timer, ghost_resume_item
local ghost_revive_retry=0
local ghost_elapsed_key="ew_foxy_ghost_elapsed_v1"
local ghost_elapsed_saved
local function save_ghost_elapsed(elapsed,force)
    elapsed=math.max(0,math.min(timed_ghost.timeout,math.floor(elapsed or 0)))
    if ghost_elapsed_saved==nil then ghost_elapsed_saved=tonumber(GlobalsGetValue(ghost_elapsed_key,"0")) or 0 end
    if force or math.abs(elapsed-ghost_elapsed_saved)>=60 then
        ghost_elapsed_saved=elapsed
        GlobalsSetValue(ghost_elapsed_key,tostring(elapsed))
    end
end

local function reset_ghost_timer()
    ghost_timer,ghost_resume_item=nil,nil
    ghost_revive_retry=0
    save_ghost_elapsed(0,true)
end

-- Resume a saved timer only for the actual saved heart, once. A living
-- rejoin, a new death or a dropped heart must never inherit an old timer.
local function load_ghost_timer(item)
    if ctx.proxy_opt.no_notplayer and GameHasFlagRun("ew_flag_notplayer_active")
        and EntityHasTag(item,"heart_statue") then
        GameRemoveFlagRun("ew_foxy_timeout_ghost")
        if not ctx.proxy_opt.heart_no_ghost then
            ghost_resume_item=item
            return
        end
    end
    reset_ghost_timer()
end

local rpc = net.new_rpc_namespace()
local debug_rpc = net.new_rpc_namespace_with_id("foxy_debug_revive_v1_", true)
local debug_controller = dofile_once("mods/quant.ew/files/system/local_health/debug_revive.lua").new()
local debug_death_token, debug_last_body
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

local debug_remote, debug_pending, debug_offer = {}, {}, {}
local function debug_allowed()
    return not ctx.proxy_opt.pvp and not ctx.proxy_opt.perma_death and not ctx.run_ended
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
        debug_death_token=nil
        debug_last_body=nil
        emergency_record=nil
        escrow_recovery=nil
        return ""
    end
    if not debug_death_token then
        local index=(tonumber(GlobalsGetValue("ew_foxy_debug_death_seq","0")) or 0)+1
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
debug_rpc.opts_reliable()
function debug_rpc.episode(token,stamp)
    local peer=ctx.rpc_peer_id
    if not ctx.is_host or not peer or peer==ctx.my_id or type(token)~="string" or #token>32 then return end
    if net.rpc_report and token~="" and (type(stamp)~="number" or stamp<1 or stamp%1~=0) then return end
    debug_offer[peer]=stamp
    -- A late result for a previous death must not hide a new rescue row.
    local pending=debug_pending[peer]
    if pending and token~="" and pending.token~=token then debug_pending[peer]=nil end
    debug_remote[peer]=token
end
debug_rpc.opts_reliable()
debug_rpc.opts_everywhere()
function debug_rpc.rescue(target,token,stamp)
    debug_controller:receive(ctx.rpc_peer_id,ctx.host_id,target,ctx.my_id,token,
        debug_death_token,debug_allowed() and debug_is_dead(),stamp)
end
debug_rpc.opts_reliable()
debug_rpc.opts_everywhere()
function debug_rpc.result(token,success,stamp)
    if ctx.is_host then
        local peer=ctx.rpc_peer_id
        if debug_pending[peer] and debug_pending[peer].token==token and debug_pending[peer].stamp==stamp then
            debug_pending[peer]=nil
            local player=ctx.players[peer]
            local ru=GameTextGetTranslatedOrNot("$current_language")=="русский"
            local label=ru and (success and "Воскрешён: " or "Не удалось воскресить (копия сохранена): ")
                or (success and "Rescued: " or "Rescue failed (body backup kept): ")
            GamePrint(label .. tostring(player and player.name or peer))
            if success then debug_remote[peer]="" end
        end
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
    if ctx.proxy_opt.no_notplayer then cert=death_escrow.prepare(player_entity,encoded,escrow_scope(),death_wands) end
    local switched,result=pcall(np.SetPlayerEntity,notplayer)
    if not switched or result==false then abort();return nil end

    EntityAddTag(notplayer, "ew_notplayer")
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
        return nil
    end
    local cert,cert_token
    if debug_recovery and debug_recovery.certified then
        cert,cert_token=death_escrow.consume(escrow_scope(),base64_string)
        if not cert then return nil end
    elseif ctx.proxy_opt.no_notplayer and valid then
        -- Only a certificate bound to this run, archive and verified retirement
        -- of every original item may reconstruct the complete inventory.
        cert=death_escrow.read(escrow_scope(),base64_string)
    end
    local ok, player_entity = pcall(function()
        return util.deserialize_entity(base64.decode(base64_string), x, y)
    end)
    if not ok or not player_entity or player_entity == 0 or not EntityGetIsAlive(player_entity) then
        print("EW revive: restore failed; keeping heart: " .. tostring(player_entity))
        return nil
    end
    local active_wand,had_backup,transfer
    if not ctx.proxy_opt.no_notplayer then
        if ctx.item_claims then ctx.item_claims.park() end
        transfer=ghost_inventory.begin(notplayer,player_entity,true,death_wands)
        if not transfer then return nil end
    else
        local restored,cleaned
        if cert then
            restored,active_wand,cleaned=death_escrow.restore_inventory(player_entity,cert,death_wands)
            had_backup=true
        else
            restored,active_wand,had_backup=death_wands.restore(player_entity)
        end
        if not restored then
            death_wands.safe_destroy(player_entity)
            if cert_token then death_escrow.rollback(cert,cert_token,cleaned and not local_valid(player_entity)) end
            return nil
        end
    end
    if cert_token then
        local ok,cleared=pcall(death_wallet.set,player_entity,0)
        if not ok or not cleared then
            death_wands.safe_destroy(player_entity)
            local cleaned=not local_valid(player_entity)
            for _,r in ipairs(cert.items or {}) do
                if local_valid(r.clone) then cleaned=false end
            end
            death_escrow.rollback(cert,cert_token,cleaned)
            return nil
        end
    end
    local switched,why = pcall(np.SetPlayerEntity,player_entity)
    if not switched or why==false then
        if transfer then ghost_inventory.abort(transfer,death_wands)
        else death_wands.safe_destroy(player_entity) end
        -- If native switching throws, ownership may have changed before the
        -- exception; do not reopen this consumed transaction speculatively.
        print("EW revive: player switch failed; keeping heart: " .. tostring(why))
        return nil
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
    if not switched then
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
        if ghost_timer or ghost_resume_item then reset_ghost_timer() end
        return
    end
    local held=not timed_ghost.is_unheld_heart(player_ent)
    if not held and statue_transport.was_carried_by then
        for peer_id,p in pairs(ctx.players) do
            if not p.dc and p.entity and p.entity~=0 and EntityGetIsAlive(p.entity)
                and not EntityHasTag(p.entity,"ew_notplayer") and not EntityHasTag(p.entity,"heart_statue")
                and statue_transport.was_carried_by(player_ent,peer_id) then held=true; break end
        end
    end
    local pending=revive_rules.awaiting_revival and revive_rules.awaiting_revival(player_ent)
    if held or pending or ctx.proxy_opt.heart_no_ghost then
        if ghost_timer or ghost_resume_item then reset_ghost_timer() end
        return held,pending
    end
    -- The serialized body can be large. Check on entry and again before
    -- replacing the heart, rather than copying the entire save every frame.
    if not ghost_timer and GlobalsGetValue("ew_local_player_dead","")=="" then return end
    local now=timed_ghost.now()
    if ghost_resume_item == player_ent then
        ghost_timer=timed_ghost.resume(now,player_ent,GlobalsGetValue(ghost_elapsed_key,"0"))
    end
    ghost_resume_item=nil
    local due
    ghost_timer,due=timed_ghost.step(ghost_timer,now,player_ent,true,false,false)
    local elapsed=math.max(0,now-ghost_timer.since)
    save_ghost_elapsed(elapsed,false)
    if not due then return false,false,math.ceil((timed_ghost.timeout-elapsed)/60) end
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
        ghost_timer.since=timed_ghost.now()-timed_ghost.timeout+600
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
    load_ghost_timer(my_player.entity)
    local damage_model = EntityGetFirstComponentIncludingDisabled(my_player.entity, "DamageModelComponent")
    if damage_model ~= nil then
        ComponentSetValue2(damage_model, "wait_for_kill_flag_on_death", true)
    end
    ctx.my_player.status = { is_alive = true }

    util.ensure_component_present(my_player.entity, "LuaComponent", "ew_player_damage", {
        script_damage_received = "mods/quant.ew/files/system/local_health/grab_damage_message.lua",
    })
end

local first = true

local rescue_gui=GuiCreate()
local rescue_open=false
local rescue_confirm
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
    local ent
    if escrow_recovery then
        if local_valid(old) then return false end
        ent=fake_unpolymorph(nil,nil,{x=escrow_recovery.x,y=escrow_recovery.y,gold=0,certified=true})
        if not ent then return false end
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
        if not debug_last_body or not local_valid(old) then return false end
        -- Cancel any outstanding normal reservation without spending its source.
        if old and old~=0 then revive_rules.disarm(old) end
        ent=fake_unpolymorph(nil,nil,debug_last_body)
        if not ent then return false end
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
    util.tpcall(rpc.revive_message)
    -- Debug recovery is not a gameplay revival: no heart/plus or HP penalty.
    return true
end
local function debug_tick()
    local token=debug_episode()
    debug_controller:announce(ctx,net,debug_rpc.episode,token,GameGetFrameNum())
    local completed,success,stamp=debug_controller:run(token,debug_allowed() and debug_is_dead(),debug_restore,ctx,net)
    if completed then
        if success then
            debug_episode()
            debug_controller:announce(ctx,net,debug_rpc.episode,"",GameGetFrameNum())
        end
        debug_controller:send(net,ctx.host_id,debug_rpc.result,completed,success,stamp)
    end
end
function module.on_world_update_post()
    if not ctx.is_host or not debug_allowed() or not ctx.my_player or ctx.is_inventory_open then return end
    local rows={}
    local now=GameGetFrameNum()
    for peer,player in pairs(ctx.players) do
        local token=peer==ctx.my_id and debug_death_token or debug_remote[peer]
        if token and token~="" and not player.dc then rows[#rows+1]={peer=peer,token=token,name=player.name or peer} end
        local pending=debug_pending[peer]
        if pending and (now>pending.until_frame or debug_controller.now()>pending.expires) then
            debug_pending[peer]=nil
            local ru=GameTextGetTranslatedOrNot("$current_language")=="русский"
            GamePrint((ru and "Нет подтверждения воскрешения: " or "Rescue not confirmed: ")..tostring(player.name or peer))
        end
    end
    if #rows==0 then rescue_open=false; rescue_confirm=nil; return end
    table.sort(rows,function(a,b) return tostring(a.peer)<tostring(b.peer) end)
    GuiStartFrame(rescue_gui)
    local w,h=GuiGetScreenDimensions(rescue_gui)
    local ru=GameTextGetTranslatedOrNot("$current_language")=="русский"
    local title=ru and "Воскрешение (отладка)" or "Revive (debug)"
    local click=ctx.hud and ctx.hud.button or GuiButton
    if click(rescue_gui,879100,8,h-43,title) then
        rescue_open=not rescue_open; rescue_confirm=nil
    end
    if not rescue_open then return end
    local y=h-51-math.min(#rows,12)*12
    local count=0
    for _,row in ipairs(rows) do
        count=count+1
        -- Twelve visible rows per page are enough for ordinary EW lobby sizes;
        -- use additional columns for larger groups.
        local x=8+math.floor((count-1)/12)*125
        local ry=y+((count-1)%12)*12
        if debug_pending[row.peer] then
            GuiText(rescue_gui,x,ry,tostring(row.name)..(ru and ": ожидание" or ": waiting"))
        else
            local confirm=rescue_confirm and rescue_confirm.peer==row.peer and rescue_confirm.token==row.token
            local rollback=row.token:sub(1,9)=="fallback:"
            local label
            if rollback then
                label=(confirm and (ru and "Подтвердить БЕЗ вещей/золота: " or "Confirm NO items/gold: ")
                    or (ru and "Авар. тело без вещей/золота: " or "Emergency body, no items/gold: "))..tostring(row.name)
            elseif row.token:sub(1,7)=="escrow:" then
                label=(confirm and (ru and "Подтвердить БЕЗ золота: " or "Confirm NO gold: ")
                    or (ru and "Подтверждённый архив вещей, без золота: " or "Certified inventory, no gold: "))..tostring(row.name)
            else
                label=(confirm and (ru and "Подтвердить: " or "Confirm: ") or (ru and "Вернуть: " or "Rescue: "))..tostring(row.name)
            end
            if click(rescue_gui,879100+count,x,ry,label) then
                if confirm then
                    local stamp=debug_offer[row.peer]
                    debug_pending[row.peer]={token=row.token,stamp=stamp,until_frame=now+720,expires=debug_controller.now()+12}
                    rescue_confirm=nil
                    if not debug_controller:send(net,row.peer,debug_rpc.rescue,row.peer,row.token,stamp) then
                        debug_pending[row.peer]=nil
                        GamePrint(ru and "Воскрешение не отправлено. Проверьте связь." or "Rescue not sent. Check connection.")
                    end
                else rescue_confirm={peer=row.peer,token=row.token} end
            end
        end
    end
end

local gui = GuiCreate()

local wait_f = 0

local last_hp, last_max_hp, status_owner
local refresh_status, reset_status = dofile_once("mods/quant.ew/files/core/state_refresh.lua").new(17)
function module.on_peer_leave(peer)
    debug_remote[peer],debug_pending[peer],debug_offer[peer]=nil,nil,nil
    if peer==ctx.host_id then debug_controller:leave() end
end

function module.on_peer_welcome(peer)
    if peer==ctx.host_id then debug_controller:forget() end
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
    if debug_allowed() and ctx.proxy_opt.no_notplayer then
        if local_valid(current) then
            missing_since=nil
            checked_missing=nil
            if not GameHasFlagRun("ew_flag_notplayer_active") then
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
        or not EntityGetIsAlive(ctx.my_player.entity) then return end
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
            is_alive = not notplayer_active,
            hp = hp,
            max_hp = max_hp,
        }
        rpc.send_status(status)
    end

    local in_inventory = is_entity_in_quick_inventory(player_ent)
    if in_inventory then
        GameAddFlagRun("ew_flag_heart_picked_up")
    end

    if ctx.proxy_opt.no_notplayer and notplayer_active and EntityHasTag(player_ent,"heart_statue") then
        revive_rules.tick(player_ent, function(hit_x,hit_y)
            local ent_rev = fake_unpolymorph(hit_x,hit_y)
            if not ent_rev then return false end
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
    local heart_held,heart_pending,heart_seconds=update_ghost_timer(player_ent)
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
    if ctx.proxy_opt.no_notplayer and notplayer_active and EntityHasTag(player_ent,"heart_statue") then
        GuiStartFrame(gui)
        local w, h = GuiGetScreenDimensions(gui)
        local note
        local ru=GameTextGetTranslatedOrNot("$current_language")=="русский"
        if heart_held then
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

-- Do not lose the game if there aren't any players alive from the start. (If alive players haven't connected yet)
local gameover_primed = false

local gameover_frame_check = 0

function module.on_world_update_host()
    if GameGetFrameNum() % 60 == 15 then
        local any_player_alive = false
        for _, player_data in pairs(ctx.players) do
            local is_alive = player_data.status.is_alive
            if is_alive then
                any_player_alive = true
                break
            end
        end
        if not any_player_alive then
            if gameover_frame_check == 0 then
                gameover_frame_check = GameGetFrameNum() + 120
            elseif gameover_frame_check <= GameGetFrameNum() then
                gameover_primed = true
            end
        else
            gameover_frame_check = 0
        end
        if gameover_primed and not any_player_alive then
            print("Triggering a game over")
            rpc.trigger_game_over("No players are alive")
        end
    end
end

--function module.on_new_player_seen(new_playerdata, player_count) end

function module.on_client_spawned(peer_id, playerdata)
    if not playerdata or not playerdata.entity or playerdata.entity==0 or not EntityGetIsAlive(playerdata.entity) then return end
    playerdata.status = { is_alive = true }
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
    if not playerdata or not playerdata.entity or playerdata.entity==0 or not EntityGetIsAlive(playerdata.entity) then return end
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
        rpc.trigger_game_over(message)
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
            local player_entity = fake_unpolymorph()
            if not player_entity then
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
function rpc.trigger_game_over(message)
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
