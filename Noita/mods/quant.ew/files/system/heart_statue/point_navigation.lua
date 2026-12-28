-- Only spent-state-aware, single-use points are accepted from revive_rules.
-- This UI never creates a point and never changes the charge.
local M = {}
local map_gui,edge_gui=GuiCreate(),GuiCreate()
local gold={1,0.79,0.32,1}
local dark={0.08,0.065,0.04,1}
local loaded_map
local function camera(gui)
    GuiStartFrame(gui)
    local w,h=GuiGetScreenDimensions(gui)
    local span=(tonumber(MagicNumbersGetValue("VIRTUAL_RESOLUTION_X")) or 0)
        +(tonumber(MagicNumbersGetValue("VIRTUAL_RESOLUTION_OFFSET_X")) or 0)
    local x,y=GameGetCameraPos()
    if not w or not h or w<=0 or h<=0 or span<=0 or not x or not y then return end
    return {w=w,h=h,s=w/span,x=x,y=y}
end
local function text(gui,x,y,value,scale,rgb,z)
    GuiZSetForNextWidget(gui,z)
    GuiColorSetForNextWidget(gui,unpack(rgb))
    GuiText(gui,x,y,value,scale)
end
local function centered(gui,x,y,value,scale)
    local a,b=GuiGetTextDimensions(gui,value,scale)
    local w,h=GuiGetScreenDimensions(gui)
    a,b=a or 8,b or 10
    if a+4>w or b+4>h then return end
    x,y=math.max(2,math.min(w-a-2,x-a/2)),math.max(2,math.min(h-b-2,y-b/2))
    for _,d in ipairs({{-1,0},{1,0},{0,-1},{0,1}}) do
        text(gui,x+d[1],y+d[2],value,scale,dark,-39)
    end
    text(gui,x,y,value,scale,gold,-40)
end
function M.map_open()
    -- The map perk can run before or after the EW hook.
    local now=GameGetFrameNum()
    return loaded_map and now>=loaded_map and now-loaded_map<=1
end
function M.draw_map(my_x,my_y,points)
    local c=camera(map_gui)
    if not c then return end
    loaded_map=GameGetFrameNum()
    local pixels_per_tile=512/6
    local cells={}
    for _,point in ipairs(points) do
        local _,mapped_x=check_parallel_pos(point[1])
        local dx=mapped_x/pixels_per_tile
        local dy=(point[2]-4-10*512)/pixels_per_tile
        -- Do not clamp far-off points onto the map's border.
        if math.abs(dx)<=420 and math.abs(dy)<=240 then
            local x=c.w/2+(my_x+dx*0.5-c.x)*c.s
            local y=c.h/2+(my_y+dy*0.5-c.y)*c.s
            if x>=7 and x<=c.w-7 and y>=7 and y<=c.h-7 then
                local cell=math.floor(x/11)..":"..math.floor(y/11)
                if not cells[cell] then cells[cell]=true;centered(map_gui,x,y,"+",1.25) end
            end
        end
    end
end
function M.draw_edge_plus(point)
    if not point or M.map_open() then return end
    local c=camera(edge_gui)
    if not c then return end
    local x,y=(point[1]-c.x)*c.s,(point[2]-9-c.y)*c.s
    if math.abs(x)<c.w*0.5 and math.abs(y)<c.h*0.5 then return end
    -- The outer two margins already carry player arrows and hearts.
    local hx,hy=c.w*0.5-36,c.h*0.5-36
    if hx<=0 or hy<=0 then return end
    local k=math.min(hx/math.max(0.01,math.abs(x)),hy/math.max(0.01,math.abs(y)))
    local sx,sy=c.w*0.5+x*k,c.h*0.5+y*k
    centered(edge_gui,sx,sy,"+",1.15)
end
return M
