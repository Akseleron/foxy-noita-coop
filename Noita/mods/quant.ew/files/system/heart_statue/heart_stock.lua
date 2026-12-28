-- HP is personal; the round-coordinate point id is separate from a player's pickup flag.
-- A missing local copy can be restored from the real source reported by a peer.
local M={}
M.files={
    [1]="data/entities/items/pickup/heart.xml",
    [2]="data/entities/items/pickup/heart_better.xml",
    [3]="data/entities/items/pickup/heart_evil.xml",
    [4]="data/entities/items/pickup/heart_fullhp.xml",
    [5]="data/entities/items/pickup/heart_fullhp_temple.xml",
}
local orb_files={[8]=M.files[1],[9]=M.files[3]}
M.kind={}
for k,v in pairs(M.files) do M.kind[v]=k end
local tag="ew_foxy_personal_heart_slot"
local copy_tag="ew_foxy_personal_heart"
local seen,placed={},{}
local scope=""

function M.enter_map(tag)
    scope=tag
    seen,placed={},{}
end

local function record(x,y,kind)
    if not (M.files[kind] or orb_files[kind]) or type(x)~="number" or type(y)~="number"
        or x~=x or y~=y or math.abs(x)>=1000000 or math.abs(y)>=1000000 then return end
    x,y=math.floor(x+0.5),math.floor(y+0.5)
    return kind.."_"..x.."_"..y,x,y
end
M.key=record

function M.anchor(e)
    local com=EntityGetFirstComponentIncludingDisabled(e,"VariableStorageComponent",tag)
    if not com or com==0 then return end
    local a,b,c=ComponentGetValue2(com,"value_string"):match("^(%d+)_(%-?%d+)_(%-?%d+)$")
    if a then return tonumber(b),tonumber(c),tonumber(a) end
end

function M.picked(id)
    return GameHasFlagRun("ew_foxy_heart_personal_taken_"..scope..id)
end

local function tag_copy(e,id)
    if not EntityHasTag(e,copy_tag) then EntityAddTag(e,copy_tag) end
    if not EntityHasTag(e,"ew_foxy_personal_item") then EntityAddTag(e,"ew_foxy_personal_item") end
    if not EntityHasTag(e,"ew_no_enemy_sync") then EntityAddTag(e,"ew_no_enemy_sync") end
    local anchor=EntityGetFirstComponentIncludingDisabled(e,"VariableStorageComponent",tag)
    if not anchor or anchor==0 then
        EntityAddComponent2(e,"VariableStorageComponent",{_tags=tag,value_string=id})
    end
    placed[id]=e
end

local function nearby_candidate(x,y,kind,adopting)
    local best,bestd
    for _,t in ipairs({copy_tag,"drillable"}) do
        for _,e in ipairs(EntityGetInRadiusWithTag(x,y,22,t) or {}) do
            if e~=adopting and EntityGetIsAlive(e) and EntityGetRootEntity(e)==e and M.kind[EntityGetFilename(e)]==kind
                and not EntityHasTag(e,"ew_foxy_orb_no_charge") then
                local ex,ey=M.anchor(e)
                if not ex and not adopting then ex,ey=EntityGetTransform(e) end
                if ex and ey then
                    local d=(ex-x)^2+(ey-y)^2
                    if d <= 8^2 and (not bestd or d<bestd) then best,bestd=e,d end
                end
            end
        end
    end
    return best
end

function M.picked_near(x,y,kind,map)
    if not M.files[kind] then return false end
    for bx=math.floor((x-8)/32),math.floor((x+8)/32) do
        for by=math.floor((y-8)/32),math.floor((y+8)/32) do
            local v=GlobalsGetValue("ew_foxy_hp_taken_near_"..(map or scope)..bx.."_"..by,"")
            for px,py,k in v:gmatch("(%-?%d+),(%-?%d+),([1-5]);") do
                if tonumber(k)==kind and (tonumber(px)-x)^2+(tonumber(py)-y)^2<=8^2 then return true end
            end
        end
    end
    return false
end

-- Record the original position before the floating sprite moves or the item
-- is picked up. A natural spawn may follow a fallback in the same chunk.
function M.adopt(e,x,y,kind)
    if not M.files[kind] or EntityHasTag(e,"ew_foxy_orb_no_charge") then return end
    local ax,ay,ak=M.anchor(e)
    if ak==kind then x,y=ax,ay end
    local id,sx,sy=record(x,y,kind)
    if not id then return end
    local other=placed[id]
    local nearby=nearby_candidate(sx,sy,kind,e)
    if M.picked(id) or M.picked_near(sx,sy,kind)
        or (other and other~=e and EntityGetIsAlive(other)) or (nearby and nearby<e) then
        EntityKill(e)
        return
    end
    tag_copy(e,id)
    seen[id]=nil
    return sx,sy
end

function M.know(x,y,kind)
    local id,sx,sy=record(x,y,kind)
    if not id or seen[id] or (placed[id] and EntityGetIsAlive(placed[id]))
        or M.picked(id) or M.picked_near(sx,sy,kind) then return end
    -- Match the native pickup before making a new one. Allow natural chunk scripts
    -- time to finish before fallback on a guest that got only the world tiles.
    seen[id]={sx,sy,kind,GameGetFrameNum()+18}
end

function M.fill(x,y)
    local now=GameGetFrameNum()
    if now%6~=0 then return end
    local budget=6
    for id,v in pairs(seen) do
        if (v[1]-x)^2+(v[2]-y)^2>384^2 then
            -- The durable source index will enqueue it again on approach.
            seen[id]=nil
        elseif M.picked(id) or M.picked_near(v[1],v[2],v[3]) then
            seen[id],placed[id]=nil,nil
        elseif placed[id] and EntityGetIsAlive(placed[id]) then
            seen[id]=nil
        elseif (v[1]-x)^2+(v[2]-y)^2<=230^2 and v[4]<=now then
            local sx,sy,k=v[1],v[2],v[3]
            local same=not orb_files[k] and nearby_candidate(sx,sy,k)
            if same then
                tag_copy(same,id)
                seen[id]=nil
            elseif DoesWorldExistAt(sx-12,sy-12,sx+12,sy+12) then
                -- A previously created heart is not necessarily a consumed
                -- heart. Preserve the legacy orb fallback's separate receipt.
                local flag="ew_foxy_heart_personal_created_"..id
                if not orb_files[k] or not GameHasFlagRun(flag) then
                    local e=EntityLoad(M.files[k] or orb_files[k],sx,sy)
                    if e and e~=0 and EntityGetIsAlive(e) then
                        if orb_files[k] then
                            EntityAddTag(e,"ew_foxy_orb_no_charge")
                            GameAddFlagRun(flag)
                        end
                        tag_copy(e,id);seen[id]=nil
                    end
                else
                    seen[id]=nil
                end
                budget=budget-1
            end
            if budget==0 then break end
        end
    end
end
return M
