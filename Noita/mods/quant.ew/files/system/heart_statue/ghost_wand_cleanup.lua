-- A copy of the real death-time wand (or its spell) belongs to its ghost only.
-- The original remains in the serialized body; copies never become world loot.
local function clean()
    local wand=GetUpdatedEntityID()
    if not EntityGetIsAlive(wand) then return end
    local root=EntityGetRootEntity(wand)
    if not root or root==wand or not EntityGetIsAlive(root) or not EntityHasTag(root,"ew_foxy_timeout_ghost") then
        EntityKill(wand)
    elseif EntityHasTag(wand,"wand") then
        local item=EntityGetFirstComponentIncludingDisabled(wand,"ItemComponent")
        if item and not ComponentGetValue2(item,"permanently_attached") then
            ComponentSetValue2(item,"permanently_attached",true)
        end
    end
end
function throw_item() clean() end
clean()
