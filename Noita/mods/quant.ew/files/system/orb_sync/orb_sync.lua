local rpc=net.new_rpc_namespace()
local module={}
local catalog=dofile_once("mods/quant.ew/files/system/orb_sync/catalog.lua")
local progress=dofile_once("mods/quant.ew/files/system/orb_sync/progress.lua")
local private=dofile_once("mods/quant.ew/files/system/orb_sync/private.lua")
local report="foxy.ew.orbs.found.v5"
local generation,last_count=nil,-1
local known,announced={},{}
local dirty,removed=true,false

local function retire(e,id)
    if EntityHasTag(e,"ew_foxy_orb_reward_proxy") or private.adopt(e,id) then return end
    if known[id] or progress.waiting(id) then EntityKill(e) end
end

local function refresh_generation()
    local current=catalog.generation()
    if current~=generation then
        generation,last_count=current,-1
        known,announced={},{}
        dirty,removed=true,false
        progress.reset()
        private.reset()
    end
end

local function receive(peer,ids,places,epoch)
    if ctx.run_ended or not peer or peer==ctx.my_id then return end
    if not ctx.is_host and peer~=ctx.host_id then return end
    local source=ctx.players[peer]
    if not source or source.dc then return end
    refresh_generation()
    if epoch~=generation and not (epoch==nil and generation==0) then return end
    local accepted=progress.request(ids,known)
    if not accepted then return end
    -- Locations are restricted to IDs present in this same progress report.
    -- The first accepted source is stable, including after simultaneous E.
    if type(places)=="table" and #places<=512 then
        for i=1,#places do
            local loc=places[i]
            if type(loc)=="table" and accepted[loc[1]]
                and catalog.remember(loc[1],loc[2],loc[3],loc[4]) then
                if ctx.is_host then dirty=true end
            end
        end
    end
    if progress.active() then removed=false end
end

-- Keep the existing RPC number, even with no transmitted orbs. A guest
-- reports directly to its host. Only the host fans the merged result out.
rpc.opts_reliable()
function rpc.update_orbs(ids,places,epoch)
    if ctx.rpc_peer_id==ctx.host_id then receive(ctx.rpc_peer_id,ids,places,epoch) end
end

net.net_handling.mod[report]=function(peer,data)
    if ctx.is_host and type(data)=="table" and data[3]~=nil then
        receive(peer,data[1],data[2],data[3])
    end
end

local function player()
    if not ctx.ready or ctx.run_ended or ctx.proxy_opt.foxy_recovering then return end
    local p=ctx.my_player and ctx.my_player.entity
    if p and p~=0 and EntityGetIsAlive(p) and not EntityHasTag(p,"polymorphed")
        and EntityHasTag(p,"player_unit") then return p end
end

local function update_known(count)
    known={}
    for _,id in ipairs(progress.found()) do
        if catalog.valid_id(id) then known[id]=true end
    end
    last_count=count
    dirty,removed=true,false
end

local function publish()
    local ids,places={},{}
    for id in pairs(known) do
        ids[#ids+1]=id
        if private.enabled() then
            local info=catalog.lookup(id)
            if info then places[#places+1]=info end
        end
    end
    dirty=false
    if #ids==0 then return end
    if ctx.is_host then rpc.update_orbs(ids,places,generation)
    else net.send_to_host(report,{ids,places,generation},true) end
end

local function personal_rewards()
    -- Shared health already receives a team-wide increase from heart_pickups.
    -- PvP retains its competitive pickup behaviour.
    return ctx.proxy_opt.game_mode=="local_health" and not ctx.proxy_opt.pvp
end

function module.on_world_initialized()
    if personal_rewards() then GameAddFlagRun("ew_foxy_personal_hp_active")
    else GameRemoveFlagRun("ew_foxy_personal_hp_active") end
end

function module.on_late_init()
    if personal_rewards() then
        dofile_once("mods/quant.ew/files/system/orb_sync/assets.lua").prepare()
    end
end

function module.on_new_entity(arr)
    for _,ent in ipairs(arr) do
        if not EntityGetIsAlive(ent) then goto continue end
        if EntityHasTag(ent,catalog.private_tag) then
            private.adopt(ent,catalog.copy_id(ent))
            goto continue
        end
        local comp=EntityGetFirstComponent(ent,"OrbComponent")
        if comp then
            retire(ent,ComponentGetValue2(comp,"orb_id"))
            goto continue
        elseif EntityGetFilename(ent)=="data/entities/base_item.xml" then
            EntityKill(ent)
            goto continue
        end
        -- Preserve the upstream wand pickup range.
        local ability=EntityGetFirstComponentIncludingDisabled(ent,"AbilityComponent")
        if ability and ComponentGetValue2(ability,"use_gun_script") then
            local item=EntityGetFirstComponentIncludingDisabled(ent,"ItemComponent")
            if item then ComponentSetValue2(item,"item_pickup_radius",256) end
        end
        ::continue::
    end
end

function module.on_should_send_updates() dirty=true end

function module.on_world_update()
    if ctx.run_ended then return end
    local frame=GameGetFrameNum()
    if not generation or frame%30==0 then refresh_generation() end
    local count=GameGetOrbCountThisRun()
    if count~=last_count then update_known(count) end
    local p=player()
    if progress.active() then progress.tick(known,p,frame) end
    if not p then return end
    if not removed then
        removed=true
        if count>0 or progress.active() then
            for _,e in ipairs(EntityGetWithTag("hittable") or {}) do
                local c=EntityGetFirstComponent(e,"OrbComponent")
                if c then retire(e,ComponentGetValue2(c,"orb_id")) end
            end
        end
    end
    if (dirty or frame%30==7) and count>0 and private.enabled() then
        for id in pairs(known) do
            if ctx.is_host and ctx.proxy_opt.no_notplayer and not announced[id] then
                local point=catalog.lookup(id)
                if point then
                    local rules=dofile_once("mods/quant.ew/files/system/heart_statue/revive_rules.lua")
                    rules.announce_orb(point[2],point[3])
                    announced[id]=true
                end
            end
            private.visit(id)
        end
    end
    if dirty or frame%300==23 then publish() end
end
return module
