local inventory_helper = {}
local statue_transport = dofile_once("mods/quant.ew/files/system/heart_statue/transport.lua")
local heart_statue_legs = dofile_once("mods/quant.ew/files/system/heart_statue/legs.lua")

local function entity_is_wand(entity_id)
    local ability_component = EntityGetFirstComponentIncludingDisabled(entity_id, "AbilityComponent")
    if not ability_component or ability_component==0 then
        return false
    end
    return ComponentGetValue2(ability_component, "use_gun_script") == true
end

function inventory_helper.get_all_inventory_items(player_data)
    local items = GameGetAllInventoryItems(player_data.entity) or {}
    local result = {}
    local kill = {}
    for _, item in pairs(items) do
        if EntityGetFilename(item) == "data/entities/base_item.xml" then
            table.insert(kill, item)
            goto continue
        end
        table.insert(result, item)
        for _, sub_item in ipairs(EntityGetAllChildren(item) or {}) do
            table.insert(result, sub_item)
        end
        ::continue::
    end
    for _, item in ipairs(kill) do
        EntityKill(item)
    end
    return result
end

-- Check both inventory containers before sending or replacing a full
-- remote snapshot. A half-created peer body is not an empty inventory.
function inventory_helper.has_complete_inventory(player)
    if not player or player==0 or not EntityGetIsAlive(player) then return false end
    local c=EntityGetFirstComponentIncludingDisabled(player,"Inventory2Component")
    if not c or c==0 then return false end
    local quick,full=false,false
    for _,child in ipairs(EntityGetAllChildren(player) or {}) do
        if EntityGetIsAlive(child) then
            local name=EntityGetName(child)
            if name=="inventory_quick" then quick=true end
            if name=="inventory_full" then full=true end
        end
    end
    return quick and full
end

function inventory_helper.get_inventory_items(player_data, inventory_name)
    local player = player_data.entity
    if not player then
        return {}
    end
    local inventory

    local player_child_entities = EntityGetAllChildren(player)
    if player_child_entities ~= nil then
        for i, child_entity in ipairs(player_child_entities) do
            local child_entity_name = EntityGetName(child_entity)

            if child_entity_name == inventory_name then
                inventory = child_entity
            end
        end
    end

    if inventory == nil then
        return {}
    end

    local items = {}
    for i, v in ipairs(EntityGetAllChildren(inventory) or {}) do
        local item_component = EntityGetFirstComponentIncludingDisabled(v, "ItemComponent")
        if item_component then
            table.insert(items, v)
        end
    end
    return items
end

function inventory_helper.serialize_single_item(item)
    local x, y = EntityGetTransform(item)
    local item_data = { util.serialize_entity(item), x, y }
    local item_cost_component = EntityGetFirstComponentIncludingDisabled(item, "ItemCostComponent")
    if item_cost_component and item_cost_component ~= 0 then
        local cost = ComponentGetValue2(item_cost_component, "cost")
        local stealable = ComponentGetValue2(item_cost_component, "stealable")
        item_data.shop_info = { cost, stealable }
    end

    return item_data
end

function inventory_helper.deserialize_single_item(item_data, local_ent, on_created)
    local x, y = item_data[2], item_data[3]
    local item
    if local_ent then
        item = util.deserialize_entity(item_data[1], x, y)
    else
        -- Track the replica before decoding it, so even an exception inside
        -- the native deserializer cannot leave a loose ghost/duplicate.
        item=EntityCreateNew()
        if not item or item==0 then error("inventory replica allocation failed") end
        if on_created then on_created(item) end
        local ok,err
        if x==nil or y==nil then ok,err=pcall(np.DeserializeEntity,item,item_data[1])
        else ok,err=pcall(np.DeserializeEntity,item,item_data[1],x,y) end
        if not ok or not EntityGetIsAlive(item)
            or EntityGetFirstComponentIncludingDisabled(item,"WorldStateComponent")~=nil then
            if EntityGetIsAlive(item) then EntityKill(item) end
            error(ok and "invalid inventory replica" or tostring(err))
        end
    end
    local ability = EntityGetFirstComponentIncludingDisabled(item, "AbilityComponent")
    if ability ~= nil then
        ComponentSetValue2(ability, "mNextFrameUsable", 0)
        ComponentSetValue2(ability, "mCastDelayStartFrame", 0)
        ComponentSetValue2(ability, "mReloadNextFrameUsable", 0)
    end
    if not local_ent then
        for _, v in ipairs(EntityGetComponentIncludingDisabled(item, "VariableStorageComponent") or {}) do
            if ComponentGetValue2(v, "name") == "ew_gid_lid" then
                ComponentSetValue2(v, "value_bool", false)
                break
            end
        end
    end

    return item
end

function inventory_helper.get_item_data(player_data, fresh)
    fresh = fresh or false

    local player = player_data.entity
    local inventory2Comp = EntityGetFirstComponentIncludingDisabled(player, "Inventory2Component")
    if (not inventory2Comp) or inventory2Comp == 0 then
        return {}, {}
    end

    local mActiveItem = ComponentGetValue2(inventory2Comp, "mActiveItem")
    local wandData = {}
    local spellData = {}
    for _, item in ipairs(inventory_helper.get_inventory_items(player_data, "inventory_quick") or {}) do
        local item_comp = EntityGetFirstComponentIncludingDisabled(item, "ItemComponent")
        local slot_x, slot_y = ComponentGetValue2(item_comp, "inventory_slot")
        local item_x, item_y = EntityGetTransform(item)

        local immortal = EntityGetFirstComponentIncludingDisabled(item, "LuaComponent", "ew_immortal")
        if immortal and immortal ~= 0 then
            EntityRemoveComponent(item, immortal)
        end
        local damage_component = EntityGetFirstComponentIncludingDisabled(item, "DamageModelComponent")
        if damage_component and damage_component ~= 0 then
            ComponentSetValue2(damage_component, "wait_for_kill_flag_on_death", false)
        end

        SetRandomSeed(item + slot_x + item_x, slot_y + item_y)

        local var = EntityGetFirstComponentIncludingDisabled(item, "VariableStorageComponent", "ew_egg")
        if var and var~=0 then
            table.insert(wandData, {
                egg = ComponentGetValue2(var, "value_int"),
                slot_x = slot_x,
                slot_y = slot_y,
                active = (mActiveItem == item),
            })
        elseif entity_is_wand(item) then
            table.insert(wandData, {
                data = inventory_helper.serialize_single_item(item),
                slot_x = slot_x,
                slot_y = slot_y,
                active = (mActiveItem == item),
                is_wand = true,
                old_id = item,
            })
        elseif not EntityHasTag(item, "polymorphed_player") then
            table.insert(wandData, {
                data = inventory_helper.serialize_single_item(item),
                slot_x = slot_x,
                slot_y = slot_y,
                active = (mActiveItem == item),
            })
        else
            local data = player_fns.get_player_data_by_local_entity_id(item)
            if data ~= nil then
                local peer_id = data.peer_id
                table.insert(wandData, {
                    peer_id = peer_id,
                    slot_x = slot_x,
                    slot_y = slot_y,
                    active = (mActiveItem == item),
                })
            end
        end
    end

    for _, item in ipairs(inventory_helper.get_inventory_items(player_data, "inventory_full") or {}) do
        local item_comp = EntityGetFirstComponentIncludingDisabled(item, "ItemComponent")
        local slot_x, slot_y = ComponentGetValue2(item_comp, "inventory_slot")
        local item_x, item_y = EntityGetTransform(item)

        local immortal = EntityGetFirstComponentIncludingDisabled(item, "LuaComponent", "ew_immortal")
        if immortal and immortal ~= 0 then
            EntityRemoveComponent(item, immortal)
        end
        local damage_component = EntityGetFirstComponentIncludingDisabled(item, "DamageModelComponent")
        if damage_component and damage_component ~= 0 then
            ComponentSetValue2(damage_component, "wait_for_kill_flag_on_death", false)
        end

        SetRandomSeed(item + slot_x + item_x, slot_y + item_y)

        -- local item_id = entity.GetVariable(item, "arena_entity_id")

        -- GlobalsSetValue(tostring(item) .. "_item", tostring(k))
        if entity_is_wand(item) then
            table.insert(spellData, {
                data = inventory_helper.serialize_single_item(item),
                -- id = item_id or (item + Random(1, 10000000)),
                slot_x = slot_x,
                slot_y = slot_y,
                active = (mActiveItem == item),
                is_wand = true,
            })
        else
            table.insert(spellData, {
                data = inventory_helper.serialize_single_item(item),
                -- id = item_id or (item + Random(1, 10000000)),
                slot_x = slot_x,
                slot_y = slot_y,
                active = (mActiveItem == item),
            })
        end
    end

    return wandData, spellData
end

local function pickup_item(entity, item)
    local item_component = EntityGetFirstComponentIncludingDisabled(item, "ItemComponent")
    if item_component then
        ComponentSetValue2(item_component, "has_been_picked_by_player", true)
    end
    if EntityGetParent(item) ~= 0 then
        EntityRemoveFromParent(item)
    end
    EntityAddChild(entity, item)

    EntitySetComponentsWithTagEnabled(item, "enabled_in_world", false)
    EntitySetComponentsWithTagEnabled(item, "enabled_in_hand", false)
    EntitySetComponentsWithTagEnabled(item, "enabled_in_inventory", true)

end

-- Replicas arrive in a specific slot. Never run game pickup callbacks for them
-- or rely on the current spectator/global player. Ghosts have no slot owner
-- argument, so locate their own inventory before attaching the copy.
function inventory_helper.store_wand(owner, wand, slot_owner)
    if not slot_owner then
        local c = EntityGetFirstComponentIncludingDisabled(wand, "ItemComponent")
        local name = c and ComponentGetValue2(c, "preferred_inventory")
        local dest = name == "FULL" and "inventory_full" or "inventory_quick"
        for _, container in ipairs(EntityGetAllChildren(owner) or {}) do
            if EntityGetName(container) == dest then
                slot_owner = container
                break
            end
        end
    end
    if not slot_owner or EntityGetParent(slot_owner) ~= owner then return false end
    pickup_item(slot_owner, wand)
    local fx = EntityGetFirstComponentIncludingDisabled(wand, "SpriteParticleEmitterComponent")
    if fx and fx ~= 0 then EntitySetComponentIsEnabled(wand, fx, false) end
    return EntityGetParent(wand) == slot_owner
end

local function remove_non_send(item)
    for _, com in ipairs(EntityGetAllComponents(item) or {}) do
        if ComponentHasTag(com, "ew_remove_on_send") then
            EntityRemoveComponent(item, com)
        end
    end
end

local function get_item(itemInfo, inv, player, local_ent, on_created)
    --local x, y = EntityGetTransform(player)
    local item_entity
    local item
    -- get_item_data only encodes a carried peer in a quick slot. A
    -- mixed record must never take the wand/egg placement or cleanup path.
    if itemInfo.peer_id ~= nil and (itemInfo.is_wand or itemInfo.egg ~= nil
        or EntityGetName(inv) ~= "inventory_quick") then return nil, true end
    if itemInfo.egg ~= nil then
        for _, ent in ipairs(EntityGetWithTag("egg_item")) do
            local var = EntityGetFirstComponentIncludingDisabled(ent, "VariableStorageComponent", "ew_egg")
            if ComponentGetValue2(var, "value_int") == itemInfo.egg then
                item = ent
                break
            end
        end
    elseif itemInfo.peer_id ~= nil then
        -- The inventory may be stale: if that player has since revived, their entity is a real
        -- player again and must not be picked up (it'd be hidden in our inventory, then killed
        -- on the next sync, since set_item_data only spares polymorphed_player items).
        -- The ordinary and timed AI bodies also have polymorphed_player.
        -- Resolve the *current* form before reparenting or hiding anything.
        -- A real carried heart has a disabled ItemComponent while in hand.
        local carried = ctx.players[itemInfo.peer_id]
        local e = carried and carried.entity
        if e and e ~= 0 and e ~= player and EntityGetIsAlive(e)
            and EntityHasTag(e, "polymorphed_player")
            and (not EntityHasTag(e, "ew_notplayer") or EntityHasTag(e, "heart_statue"))
            and not statue_transport.blocked(e, (player_fns.get_player_data_by_local_entity_id(player) or {}).peer_id) then
            local component = EntityGetFirstComponentIncludingDisabled(e, "ItemComponent")
            if component and component ~= 0 then item = e end
        end
    else
        item = inventory_helper.deserialize_single_item(itemInfo.data, local_ent, on_created)
        remove_non_send(item)
    end

    if item == nil then
        -- A carried peer that already revived must not be reattached.
        return nil,itemInfo.peer_id~=nil
    end

    if itemInfo.egg ~= nil then
        pickup_item(inv, item)
        item_entity = item
    elseif itemInfo.is_wand then
        if not inventory_helper.store_wand(player, item, inv) then
            -- Only the new deserialized replica belongs to this transaction.
            if EntityGetIsAlive(item) then EntityKill(item) end
            return nil, false
        end
        item_entity = item
    elseif itemInfo.peer_id ~= nil then
        pickup_item(inv, item)
        heart_statue_legs.clear_if_held(item)
        item_entity = item
        np.SetActiveHeldEntity(player, item, false, false)
    else
        --EntityAddTag(item, "ew_client_item")
        pickup_item(inv, item)
        item_entity = item
    end
    -- A deserialized representation of somebody else's private item is not
    -- another piece of world loot. If the inventory disappeared mid-sync,
    -- discard only this failed remote representation, never the owner's item.
    if not item_entity or item_entity==0 or not EntityGetIsAlive(item_entity) then return nil,false end
    if not local_ent and EntityGetRootEntity(item_entity)~=player then
        -- A failed deserialized representation must never become loose world
        -- loot. Eggs and carried players are existing world entities, not
        -- replicas made by this call, and must never be destroyed here.
        if itemInfo.egg==nil and itemInfo.peer_id==nil then EntityKill(item_entity) end
        return nil,false
    end
    ewext.notrack(item_entity)
    local itemComp = EntityGetFirstComponentIncludingDisabled(item_entity, "ItemComponent")
    if itemComp ~= nil then
        ComponentSetValue2(itemComp, "inventory_slot", itemInfo.slot_x, itemInfo.slot_y)
    end
    if not local_ent then
        if itemInfo.egg == nil
            and not EntityHasTag(item_entity, "heart_statue") then -- Don't kill Heart Statue, it will destroy player entity
            EntityAddComponent(item_entity, "LuaComponent", {
                script_throw_item = "mods/quant.ew/files/resource/cbs/throw_item.lua",
            })
        end
        local notify = EntityGetFirstComponentIncludingDisabled(item_entity, "LuaComponent", "ew_notify_component")
        if notify ~= nil then
            EntityRemoveComponent(item_entity, notify)
        end
    end
    if itemInfo.active then
        return item_entity,true,item_entity
    end
    return nil,true,item_entity
end

function inventory_helper.set_item_data(item_data, player_data, local_ent, has_spells)
    local spells
    if has_spells then
        if type(item_data)~="table" then return false end
        spells = item_data[2]
        item_data = item_data[1]
    end
    if type(item_data)~="table" or (spells~=nil and type(spells)~="table") then return false end
    local player = player_data.entity
    if not player or not EntityGetIsAlive(player) then return false end
    -- Remote snapshot constraints are intentionally distinct from the existing
    -- local death/form-transition restore path. Never accept a remote packet
    -- as an instruction to replace a real local player's inventory.
    if not local_ent and not EntityHasTag(player,"ew_client") then return false end
    local inventory2Comp = EntityGetFirstComponentIncludingDisabled(player, "Inventory2Component")
    if not inventory2Comp or inventory2Comp==0 then return false end
    local inv_quick, inv_full
    for _,child in ipairs(EntityGetAllChildren(player) or {}) do
        if EntityGetIsAlive(child) then
            local name=EntityGetName(child)
            if name=="inventory_quick" then inv_quick=child end
            if name=="inventory_full" then inv_full=child end
        end
    end
    -- Preflight both containers before deleting even a single old replica.
    if not inv_quick or (spells~=nil and not inv_full) then return false end
    local old={}
    for _,item in ipairs(EntityGetAllChildren(inv_quick) or {}) do
        if not EntityHasTag(item,"polymorphed_player")
            and EntityGetFirstComponentIncludingDisabled(item,"VariableStorageComponent","ew_egg")==nil then
            old[item]=true
        end
    end
    if spells~=nil then
        for _,item in ipairs(EntityGetAllChildren(inv_full) or {}) do old[item]=true end
    end
    -- Remote ordinary replicas can be staged before replacing the old
    -- inventory. No local inventory is staged: the established death/form
    -- restore path still owns its transaction.
    local staged=not local_ent
    if not staged then for item in pairs(old) do EntityKill(item) end end
    local active_item_entity
    local complete=true
    local created={}
    local function add(itemInfo,inv)
        if staged then
            local success,e,ok,new_entity=pcall(get_item,itemInfo,inv,player,local_ent,function(e) created[e]=true end)
            if success and new_entity and itemInfo.egg==nil and itemInfo.peer_id==nil then created[new_entity]=true end
            if success and e and inv==inv_quick then active_item_entity=e end
            if not success or not ok then complete=false end
        else
            local e,ok=get_item(itemInfo,inv,player,local_ent)
            if e and inv==inv_quick then active_item_entity=e end
            if not ok then complete=false end
        end
    end
    for _,itemInfo in ipairs(item_data) do
        if not staged or (itemInfo.egg==nil and itemInfo.peer_id==nil) then add(itemInfo,inv_quick) end
    end
    if spells~=nil then
        for _,itemInfo in ipairs(spells) do
            if itemInfo.slot_x>ComponentGetValue2(inventory2Comp,"full_inventory_slots_x") then
                ComponentSetValue2(inventory2Comp,"full_inventory_slots_x",itemInfo.slot_x)
            end
            if itemInfo.slot_y>ComponentGetValue2(inventory2Comp,"full_inventory_slots_y") then
                ComponentSetValue2(inventory2Comp,"full_inventory_slots_y",itemInfo.slot_y)
            end
            add(itemInfo,inv_full)
        end
    end
    if staged then
        if complete then
            -- Existing shared eggs/carried peers are attached only after
            -- ordinary item decoding succeeded. Never duplicate/destroy them.
            for _,itemInfo in ipairs(item_data) do
                if itemInfo.egg~=nil or itemInfo.peer_id~=nil then add(itemInfo,inv_quick) end
            end
        end
        if not complete then
            -- Also catches a constructor error after attaching a new replica.
            for _,inv in ipairs({inv_quick,inv_full}) do
                for _,item in ipairs(EntityGetAllChildren(inv) or {}) do
                    if not old[item] and not EntityHasTag(item,"polymorphed_player")
                        and EntityGetFirstComponentIncludingDisabled(item,"VariableStorageComponent","ew_egg")==nil then
                        created[item]=true
                    end
                end
            end
            for item in pairs(created) do if EntityGetIsAlive(item) then EntityKill(item) end end
            return false
        end
        for item in pairs(old) do if EntityGetIsAlive(item) then EntityKill(item) end end
    end
    if active_item_entity then np.SetActiveHeldEntity(player,active_item_entity,false,false) end
    async(function()
        wait(1)
        if not EntityGetIsAlive(player) then return end
        local inv=EntityGetFirstComponentIncludingDisabled(player,"Inventory2Component")
        if inv and inv~=0 then ComponentSetValue2(inv,"mForceRefresh",true) end
    end)
    return complete
end

local function ensure_notify_component(ent)
    local notify = EntityGetFirstComponentIncludingDisabled(ent, "LuaComponent", "ew_des_lua")
    if notify == nil then
        EntityAddComponent2(ent, "LuaComponent", {
            _tags = "enabled_in_world,enabled_in_hand,enabled_in_inventory,ew_des_lua,ew_remove_on_send",
            script_throw_item = "mods/quant.ew/files/system/entity_sync_helper/item_notify.lua",
        })
    end
end

-- Keep a compact vector of exact (entity, x, y) tuples per body. The old
-- count and modular hash missed same-size replacements and both diagonal
-- moves and ID wrap. Reuse storage on the frequent, unchanged path.
function inventory_helper.has_inventory_changed(player_data)
    local entity = player_data.entity
    if not entity or entity == 0 or not EntityGetIsAlive(entity) then return false end
    local items = GameGetAllInventoryItems(entity)
    if not items and not inventory_helper.has_complete_inventory(entity) then return false end
    local state = player_data.inventory_watch
    local fresh = not state or state.entity ~= entity
    if fresh then
        state = { entity = entity, count = 0 }
        player_data.inventory_watch = state
    end
    local count = items and #items or 0
    local changed = fresh or count ~= state.count
    for i = 1, count do
        local item = items[i]
        local index = i * 3 - 2
        if state[index] ~= item then
            ensure_notify_component(item)
            for _, child in ipairs(EntityGetAllChildren(item) or {}) do
                ensure_notify_component(child)
            end
            state[index] = item
            changed = true
        end
        local item_comp = EntityGetFirstComponentIncludingDisabled(item, "ItemComponent")
        local x, y
        if item_comp and item_comp ~= 0 then x, y = ComponentGetValue2(item_comp, "inventory_slot") end
        if state[index + 1] ~= x or state[index + 2] ~= y then
            state[index + 1], state[index + 2] = x, y
            changed = true
        end
    end
    for i = count * 3 + 1, state.count * 3 do state[i] = nil end
    state.count = count
    return changed
end

function inventory_helper.setup_inventory()
    for _, ent in ipairs(inventory_helper.get_all_inventory_items(ctx.my_player) or {}) do
        ensure_notify_component(ent)
    end
end

return inventory_helper
