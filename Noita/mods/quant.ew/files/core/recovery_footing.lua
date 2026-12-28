-- A guest may Save & Quit on open ground, then load the old coordinates
-- after snow has accumulated. Only reconsider a previously clear, saved
-- body. Never dig, cross solid cells, trust remote coordinates or change TPS.
local M={}
local open="ew_foxy_clear_at_lock"

function M.mark(e,cc)
    local x,y=EntityGetTransform(e)
    if DoesWorldExistAt(x-5,y-8,x+5,y+2)
        and not RaytraceSurfaces(x-3,y,x+3,y)
        and not RaytraceSurfaces(x-3,y-5,x+3,y-5) then
        ComponentAddTag(cc,open)
    end
end

function M.clear(cc)
    if ComponentHasTag(cc,open) then ComponentRemoveTag(cc,open) end
end

-- Inspect the swept volume, not just the destination. Each column must
-- consist of air above one continuous layer of loose snow. Treat an
-- unknown, burning or unfamiliar cell as unsafe.
function M.lift(cx,cy,read)
    local highest,lowest=0,-12
    for x=cx-3,cx+3 do
        local first
        for y=cy-28,cy do
            local kind=read(x,y)
            if kind=="snow" then
                if y<cy-8 then return end
                first=first or y
            elseif kind~="air" or first then
                return
            end
        end
        if not first then return end
        highest=math.min(highest,first-cy)
        lowest=math.max(lowest,first-cy)
    end
    if lowest-highest>3 then return end
    return 4-highest
end

local function safe_lift(x,y)
    local cx,cy=math.floor(x+.5),math.floor(y+.5)
    if not DoesWorldExistAt(cx-5,cy-30,cx+5,cy+4)
        or not RaytraceSurfaces(x-4,y,x-1,y) or not RaytraceSurfaces(x+1,y,x+4,y) then return end
    local ffi=require("ffi")
    local world=require("noitapatcher.nsew.world_ffi")
    local grid=world.get_grid_world()
    if grid==nil then return end
    local map=grid.vtable.get_chunk_map(grid)
    local snow=CellFactory_GetType("snow")
    if map==nil or not snow or snow<0 then return end
    local n=M.lift(cx,cy,function(i,j)
        if not world.chunk_loaded(map,i,j) then return end
        local pp=world.get_cell(map,i,j)
        if pp==nil then return end
        local p=pp[0]
        if p==nil then return "air" end
        if p.vtable.get_cell_type(p)~=ffi.C.CELL_TYPE_LIQUID or p.is_burning then return end
        local mat=p.vtable.get_material(p)
        if mat~=nil and world.get_material_id(mat)==snow then return "snow" end
    end)
    if not n then return end
    for dx=-3,3 do
        if RaytracePlatforms(x+dx,y-n-15,x+dx,y-n+1) then return end
    end
    return n
end

function M.restore(e,cc)
    if not ComponentHasTag(cc,open) or not ComponentHasTag(cc,"ew_foxy_pickup_paused") then return end
    local x,y=EntityGetTransform(e)
    if not x or not y or not (math.abs(x)<16000000 and math.abs(y)<16000000) then return end
    M.pending={entity=e,cc=cc,x=x,y=y,frame=GameGetFrameNum(),pressed=0}
end

function M.tick()
    local t=M.pending
    local e,cc=t.entity,t.cc
    local age=GameGetFrameNum()-t.frame
    if age<0 or age>600 or not ctx.ready or ctx.run_ended or ctx.is_host
        or not ctx.my_player or ctx.my_player.entity~=e or not EntityGetIsAlive(e)
        or EntityHasTag(e,"ew_notplayer") or EntityHasTag(e,"ew_client")
        or not EntityHasTag(e,"player_unit")
        or EntityGetFirstComponentIncludingDisabled(e,"ControlsComponent")~=cc then
        M.pending=nil
        return
    end
    local x,y=EntityGetTransform(e)
    -- The native platformer settles against the old save before the
    -- host's ground arrives (measured up to 0.29 px on the second tick).
    -- Allow this only at load. No correction until back on the saved spot.
    local dy=math.abs(y-t.y)
    if not (math.abs(x-t.x)<=.25 and dy<=2) or (age>12 and dy>.25) then
        M.pending=nil
        return
    end
    if dy>.25 then
        t.pressed=0
        return
    end
    if ctx.recovery_guard_active or ctx.proxy_opt.foxy_recovering or ctx.is_texting or ctx.is_inventory_open
        or not ComponentGetIsEnabled(cc) or not ComponentGetValue2(cc,"enabled")
        or not (ComponentGetValue2(cc,"mButtonDownRight") or ComponentGetValue2(cc,"mButtonDownLeft")
                or ComponentGetValue2(cc,"mButtonDownFly")) then
        t.pressed=0
        return
    end
    t.pressed=t.pressed+1
    if t.pressed<18 then return end
    -- At most one attempt per restored body, even if a world read fails.
    M.pending=nil
    local ok,n=pcall(safe_lift,x,y)
    if ok and n then
        EntitySetTransform(e,x,y-n)
        print("EW recovery: freed saved player from loose snow by "..n.." px")
    end
end
return M
