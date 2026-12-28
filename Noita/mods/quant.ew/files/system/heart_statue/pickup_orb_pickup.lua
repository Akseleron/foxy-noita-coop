local original_pickup=item_pickup
local record=dofile("mods/quant.ew/files/system/heart_statue/revive_pickup.lua")
local enqueue=dofile("mods/quant.ew/files/system/heart_statue/revive_queue.lua")
local catalog=dofile_once("mods/quant.ew/files/system/orb_sync/catalog.lua")
local spawner=dofile_once("mods/quant.ew/files/system/world_wands/spawn.lua")

function item_pickup(item,picker,...)
    -- Native counter proxies have no real XML reward components. Also
    -- ignore their old callback if a proxy survived in an earlier save.
    if EntityHasTag(item,"ew_foxy_orb_reward_proxy") then return end
    local personal=GameHasFlagRun("ew_foxy_personal_hp_active")
    local id,prior,base
    if personal then
        if not picker or picker==0 or not EntityHasTag(picker,"player_unit")
            or EntityHasTag(picker,"ew_client") then return end
        local n,x,y,asset=catalog.describe(item)
        if EntityHasTag(item,catalog.private_tag) and not n then return end
        if n then
            if not catalog.claim(n) then return end
            catalog.remember(n,x,y,asset)
            id=n
            -- Only restore the vanilla component inside the real callback.
            -- It carries the world ID even in a parallel world. The native
            -- counter has already advanced, so leave enable_orb_hacks off.
            if EntityHasTag(item,catalog.private_tag) then
                prior,base=catalog.previously_known(n),asset
                EntityAddComponent2(item,"OrbComponent",{orb_id=n})
            end
            -- A previous run may have ended with this personal copy
            -- still on the ground. This run can present either XML.
            if catalog.pending_discovery(n,asset) then prior,base=false,asset end
        end
    end
    -- Unknown mod XML keeps the old health-only fallback. Known vanilla
    -- pickups create their one finite charge through the host catalogue.
    if not id then record(item,picker,7) end
    local before=id and EntitiesGetMaxID()
    local load=EntityLoad
    EntityLoad=function(file,x,y,...)
        local kind=file=="data/entities/items/pickup/heart.xml" and 8
            or (file=="data/entities/items/pickup/heart_evil.xml" and 9)
        local ent=load(file,x,y,...)
        if ent and ent~=0 and kind then
            EntityAddTag(ent,"ew_foxy_orb_no_charge")
            if personal then
                EntityAddTag(ent,"ew_foxy_personal_item")
                EntityAddTag(ent,"ew_no_enemy_sync")
                if id then
                    -- Keep the receipt on the original orb ID. Several
                    -- rewards can land at the very same recipient position.
                    EntityAddComponent2(ent,"VariableStorageComponent",{
                        _tags="ew_foxy_personal_orb_heart",value_string=catalog.generation().."_"..id,
                    })
                else
                    local key=kind.."_"..math.floor(x+0.5).."_"..math.floor(y+0.5)
                    EntityAddComponent2(ent,"VariableStorageComponent",{
                        _tags="ew_foxy_personal_heart_slot",value_string=key,
                    })
                    GameAddFlagRun("ew_foxy_heart_personal_created_"..key)
                    enqueue(x,y,kind)
                end
            end
        end
        return ent
    end
    local discovery=GameGetOrbCollectedAllTime
    if prior~=nil then
        GameGetOrbCollectedAllTime=function(probe)
            if probe==base or probe==id then return prior end
            return discovery(probe)
        end
    end
    local ok,err=pcall(original_pickup,item,picker,...)
    GameGetOrbCollectedAllTime=discovery
    EntityLoad=load
    if ok and id then catalog.settle_discovery(id) end
    if before then
        spawner.mark_cards(before+1,EntitiesGetMaxID(),"orb:"..catalog.generation()..":"..id)
    end
    if not ok then error(err,0) end
end
