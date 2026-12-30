-- Never rerun vanilla procedural wand generators after an inventory transfer.
-- The native serializer captures the actual wand and its spell children; no
-- filename loading or new action creation is involved in this path.
local M={}
local function comp(e,kind)
    local c=EntityGetFirstComponentIncludingDisabled(e,kind)
    if c and c~=0 then return c end
end
function M.prepare(e,confirmed_drop)
    if not e or e==0 or not EntityGetIsAlive(e) then return false end
    local ability=comp(e,"AbilityComponent")
    if not ability or not ComponentGetValue2(ability,"use_gun_script") then return false end
    local item=comp(e,"ItemComponent")
    if not confirmed_drop and (not item or not ComponentGetValue2(item,"has_been_picked_by_player")) then return false end
    for _,c in ipairs(EntityGetComponentIncludingDisabled(e,"LuaComponent") or {}) do
        local file=ComponentGetValue2(c,"script_source_file")
        if type(file)=="string" and file:match("^data/scripts/gun/procedural/") 
            and ComponentGetValue2(c,"execute_on_added") 
            and ComponentGetValue2(c,"remove_after_executed") then
            -- A picked wand is initialized, even when it has zero spells.
            -- Strip only the vanilla one-shot generation callback, not spell
            -- children, their fields, wand stats, or custom gameplay scripts.
            EntityRemoveComponent(e,c)
        end
    end
    return true
end
-- A vanilla wand can have an outstanding native throw without stock
-- metadata. Its detached children are still visible until end of step.
local retired,retired_frame
function M.retire(e)
    local frame=GameGetFrameNum()
    if retired_frame~=frame then retired,retired_frame={},frame end
    retired[e]=true
end
function M.retiring(e)
    return retired and retired[e] and retired_frame==GameGetFrameNum()
end
function M.ready(e)
    return e and e~=0 and EntityGetIsAlive(e) and EntityGetRootEntity(e)==e
end
return M
