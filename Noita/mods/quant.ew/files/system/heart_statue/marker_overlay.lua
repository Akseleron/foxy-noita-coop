-- Draw markers in GUI, independent of the world sprite emitter and lighting.
-- Match the visible remote-heart HUD's camera projection.
local M = {}
local gui = GuiCreate()
local scale = 1.65
local offset = {{-1,0},{1,0},{0,-1},{0,1}}
local w,h,pixels,gw,gh,cx,cy
local first_marker

function M.begin(x,y)
    GuiStartFrame(gui)
    w,h = GuiGetScreenDimensions(gui)
    local width = tonumber(MagicNumbersGetValue("VIRTUAL_RESOLUTION_X")) or 0
    local extra = tonumber(MagicNumbersGetValue("VIRTUAL_RESOLUTION_OFFSET_X")) or 0
    if width + extra <= 0 or not w or w <= 0 or not h or h <= 0 then return end
    cx,cy,pixels = x,y,w/(width+extra)
    gw,gh = GuiGetTextDimensions(gui,"+",scale)
    if not gw or gw <= 0 or not gh or gh <= 0 then gw,gh = 8,10 end
    return w/(2*pixels) + 16, h/(2*pixels) + 20
end

function M.draw(x,y,reusable)
    local sx=w*0.5+(x-cx)*pixels
    local sy=h*0.5+(y-9-cy)*pixels
    -- Edge navigation takes over outside this exact rectangle. Do not draw
    -- a second half-clipped plus in the margin. A stand has no edge marker.
    if sx <= 0 or sx >= w or sy <= 0 or sy >= h or w < gw+4 or h < gh+4 then return end
    sx=math.min(w-gw/2-2,math.max(gw/2+2,sx))
    sy=math.min(h-gh/2-2,math.max(gh/2+2,sy))
    if not first_marker then
        first_marker = true
        print("EW resurrection marker: GUI overlay active")
    end
    local a,b=sx-gw/2,sy-gh/2
    for _,d in ipairs(offset) do
        GuiZSetForNextWidget(gui,-30)
        GuiColorSetForNextWidget(gui,0.08,0.07,0.05,1)
        GuiText(gui,a+d[1],b+d[2],"+",scale)
    end
    GuiZSetForNextWidget(gui,-31)
    if reusable then
        GuiColorSetForNextWidget(gui,0.54,1,0.76,1)
    else
        GuiColorSetForNextWidget(gui,1,0.8,0.35,1)
    end
    GuiText(gui,a,b,"+",scale)
end

return M
