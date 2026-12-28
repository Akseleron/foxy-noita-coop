-- An unconfirmed shared drop must not be cast, thrown, copied into a
-- death archive, or mistaken for owned loot by other peers. Keep the
-- original entity, including every spell child, outside the body until
-- the DES owner resolves the claim. Private shop/world rewards never
-- receive a claim hook. No timer promotes a provisional item.
local M = {}
local requests = {}
local pending, granted = "ew_foxy_claim_pending", "ew_foxy_claim_granted"
local function alive(e)
    return e and e ~= 0 and EntityGetIsAlive(e)
end

local function component(e, kind, tag)
    local c
    if tag then c = EntityGetFirstComponentIncludingDisabled(e, kind, tag)
    else c = EntityGetFirstComponentIncludingDisabled(e, kind) end
    if c and c ~= 0 then return c end
end

local function pickup_hook(item)
    return component(item, "LuaComponent", "ew_foxy_claim_hook")
        or component(item, "LuaComponent", "ew_foxy_retire_hook")
end

function M.begin(item, player)
    if not ctx.my_player or ctx.my_player.entity ~= player or requests[item]
        or not alive(player) or not alive(item) or EntityHasTag(player, "ew_client") then return end
    local hook = pickup_hook(item)
    if not hook then return end
    -- A pickup callback may run before the engine selects a new wand.
    local ability = component(item, "AbilityComponent")
    local frame = GameGetFrameNum()
    if ability then
        local usable = ComponentGetValue2(ability, "mNextFrameUsable")
        if usable and usable < frame + 2 then
            ComponentSetValue2(ability, "mNextFrameUsable", frame + 2)
        end
    end
    requests[item] = { player = player, hook = hook, frame = frame }
end

local function refresh(player)
    local inv = component(player, "Inventory2Component")
    if inv then ComponentSetValue2(inv, "mForceRefresh", true) end
end

local function wand(e)
    local ability = component(e, "AbilityComponent")
    return ability and ComponentGetValue2(ability, "use_gun_script") == true or false
end

-- On the pickup frame Noita can report the default (0,0) despite an
-- existing wand there. The engine normally resolves that next tick.
-- Reserve a free coordinate in this inventory now. Never search for a
-- replacement at grant time: that could displace a later purchase.
local function reserve_slot(item, rec, name)
    local quick = name == "inventory_quick"
    local gun = quick and wand(item)
    local used = {}
    local function occupy(x, y)
        used[y] = used[y] or {}
        used[y][x] = true
    end
    for _, other in ipairs(EntityGetAllChildren(rec.parent) or {}) do
        if other ~= item and (not quick or wand(other) == gun) then
            local ic = component(other, "ItemComponent")
            if ic then occupy(ComponentGetValue2(ic, "inventory_slot")) end
        end
    end
    for _, other in pairs(requests) do
        if other.parked and other.parent == rec.parent and other.gun == gun then
            occupy(other.sx, other.sy)
        end
    end
    rec.gun, rec.quick = gun, quick
    if not used[rec.sy] or not used[rec.sy][rec.sx] then return end
    local inv = component(rec.player, "Inventory2Component")
    if inv then
        local width = ComponentGetValue2(inv, quick and "quick_inventory_slots" or "full_inventory_slots_x")
        local height = quick and 1 or ComponentGetValue2(inv, "full_inventory_slots_y")
        for row = 0, height - 1 do
            local y = quick and rec.sy or row
            for x = 0, width - 1 do
                if not used[y] or not used[y][x] then
                    rec.sx, rec.sy = x, y
                    return
                end
            end
        end
    end
    rec.full = true
end

local function park(item, rec)
    local player = rec.player
    if not alive(player) or EntityGetRootEntity(item) ~= player then return end
    local parent = EntityGetParent(item)
    if not alive(parent) then return end
    local name = EntityGetName(parent)
    if name ~= "inventory_quick" and name ~= "inventory_full" then return end
    local ic = component(item, "ItemComponent")
    if not ic then return end
    rec.parent, rec.ic = parent, ic
    rec.sx, rec.sy = ComponentGetValue2(ic, "inventory_slot")
    reserve_slot(item, rec, name)
    rec.x, rec.y = EntityGetTransform(player)
    rec.pickable = ComponentGetValue2(ic, "is_pickable")
    EntityAddTag(item, pending)
    ComponentSetValue2(ic, "is_pickable", false)
    local inv = component(player, "Inventory2Component")
    if inv then
        for _, key in ipairs({ "mActiveItem", "mActualActiveItem", "mThrowItem" }) do
            if ComponentGetValue2(inv, key) == item then
                if key == "mActiveItem" then rec.active = true end
                ComponentSetValue2(inv, key, 0)
            end
        end
    end
    EntityRemoveFromParent(item)
    EntitySetComponentsWithTagEnabled(item, "enabled_in_world", false)
    EntitySetComponentsWithTagEnabled(item, "enabled_in_hand", false)
    EntitySetComponentsWithTagEnabled(item, "enabled_in_inventory", false)
    -- Closing an outdated comparison can parent an already retired wand
    -- between post-update and pre-update. Keep its deferred kill alive,
    -- even on a replica that also had a normal claim hook.
    local retire = component(item, "LuaComponent", "ew_foxy_retire_hook")
    if retire then
        EntitySetComponentIsEnabled(item, retire, true)
        requests[item] = nil
    end
    refresh(player)
    rec.parked = true
end

-- This is also called before a synchronous death archive. A new body,
-- a full slot or death during transit makes a later grant a shared drop.
function M.park()
    if not next(requests) then return end
    for item, rec in pairs(requests) do
        if not alive(item) or pickup_hook(item) ~= rec.hook then
            requests[item] = nil
        elseif not rec.parked then
            park(item, rec)
            -- A cancelled engine interaction never moved this item. DES
            -- still owns the untouched world object, so it remains usable.
            if not rec.parked and GameGetFrameNum() - rec.frame > 30 then requests[item] = nil end
        end
    end
end

local function free_slot(rec)
    local player, parent = rec.player, rec.parent
    if rec.full or not ctx.my_player or ctx.my_player.entity ~= player or not alive(player) or not alive(parent)
        or EntityGetRootEntity(parent) ~= player or not EntityHasTag(player, "player_unit")
        or EntityHasTag(player, "ew_notplayer") or EntityHasTag(player, "ew_client")
        or EntityHasTag(player, "heart_statue") then return false end
    local health = component(player, "DamageModelComponent")
    if health and ComponentGetValue2(health, "hp") <= 0 then return false end
    for _, other in ipairs(EntityGetAllChildren(parent) or {}) do
        local ic = component(other, "ItemComponent")
        if ic then
            local x, y = ComponentGetValue2(ic, "inventory_slot")
            if x == rec.sx and y == rec.sy and (not rec.quick or wand(other) == rec.gun) then return false end
        end
    end
    return true
end

local function finish(item, rec)
    local keep = free_slot(rec)
    EntityRemoveTag(item, granted)
    EntityRemoveTag(item, pending)
    EntityRemoveComponent(item, rec.hook)
    for _, v in ipairs(EntityGetComponentIncludingDisabled(item, "VariableStorageComponent") or {}) do
        if ComponentGetValue2(v, "name") == "ew_gid_lid" then EntityRemoveComponent(item, v) end
    end
    ComponentSetValue2(rec.ic, "is_pickable", rec.pickable)
    if keep then
        ComponentSetValue2(rec.ic, "inventory_slot", rec.sx, rec.sy)
        EntityAddChild(rec.parent, item)
        EntitySetComponentsWithTagEnabled(item, "enabled_in_inventory", true)
        refresh(rec.player)
        local inv = component(rec.player, "Inventory2Component")
        if rec.active and inv and ComponentGetValue2(inv, "mActiveItem") == 0 then
            np.SetActiveHeldEntity(rec.player, item, false, false)
        end
        ctx.events.inventory_maybe_just_changed = true
    else
        EntitySetTransform(item, rec.x, rec.y)
        EntitySetComponentsWithTagEnabled(item, "enabled_in_world", true)
        CrossCall("ew_thrown", item)
    end
end

-- Only a native decision for this exact DES owner, lid and gid can set
-- the grant tag. A rejection takes the normal deferred wand kill path.
function M.settle()
    if not next(requests) then return end
    for item, rec in pairs(requests) do
        if not alive(item) or (rec.parked and component(item, "LuaComponent", "ew_foxy_retire_hook")) then
            requests[item] = nil
        elseif rec.parked and EntityHasTag(item, granted) and EntityHasTag(item, pending)
            and component(item, "LuaComponent", "ew_foxy_claim_hook") == rec.hook then
            finish(item, rec)
            requests[item] = nil
        elseif rec.parked and not rec.reported and GameGetFrameNum() - rec.frame >= 30 then
            GamePrint(GameTextGetTranslatedOrNot("$ew_foxy_claim_wait"))
            rec.reported = true
        end
    end
end

return M
