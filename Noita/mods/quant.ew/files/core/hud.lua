-- A click belongs to its widget for the entire press, including frames
-- where the row turns into a noninteractive "waiting" label.
local hud = {}

function hud.button(gui,id,x,y,label)
    local pressed=GuiButton(gui,id,x,y,label)
    if pressed then ctx.hud_press=GameGetFrameNum() end
    return pressed
end

-- Nine-piece backgrounds do not implement Noita's button hit test. Check
-- the last drawn rectangle before the next simulation step. Raw mouse
-- coordinates refer to the internal backbuffer, not the window in pixels.
local function inside_panel(frame)
    local regions=ctx.hud_regions
    if not regions then return false end
    local x,y=InputGetMousePosOnScreen()
    for _,r in pairs(regions) do
        -- Noita increments its counter inside the simulation. A post
        -- callback and the *following* pre callback see the SAME frame.
        if r.frame==frame and x>=r.left and x<r.right and y>=r.top and y<r.bottom then
            return true
        end
    end
    return false
end

function hud.pressed()
    local frame=GameGetFrameNum()
    if not InputIsMouseButtonDown(1) then
        ctx.hud_press=nil
        return false
    end
    local since=ctx.hud_press
    if not since or frame<since or (frame>since+1 and InputIsMouseButtonJustDown(1)) then
        if not inside_panel(frame) then
            ctx.hud_press=nil
            return false
        end
        ctx.hud_press=frame
    end
    return true
end

-- Keep the frame behind the labels. Use the engine's own nine-piece
-- graphic so the text remains legible over fire, snow and bright terrain.
function hud.panel(gui,id,x,y,w,h)
    GuiZSetForNextWidget(gui,2)
    GuiImageNinePiece(gui,id,x-5,y-4,w+10,h+8)
    local gw,gh=GuiGetScreenDimensions(gui)
    if not ctx.hud_regions then ctx.hud_regions={} end
    local r=ctx.hud_regions[id] or {}
    ctx.hud_regions[id]=r
    local sx,sy=1280/gw,720/gh
    r.left,r.top=(x-5)*sx,(y-4)*sy
    r.right,r.bottom=(x+w+5)*sx,(y+h+4)*sy
    r.frame=GameGetFrameNum()
    ctx.hud_panel_frame=r.frame
end

-- Player names arrive as UTF-8. Never cut a Cyrillic or CJK glyph in the
-- middle. Bound the raw input before asking the renderer about glyph widths.
local function fit(gui,value,width,limit)
    local text=tostring(value or ""):gsub("[%z\1-\31\127]","?"):gsub("%$","?")
    if #text<=limit and GuiGetTextDimensions(gui,text)<=width then return text end
    local result=""
    for glyph in text:gmatch("[^\128-\191][\128-\191]*") do
        if #result+#glyph>limit or GuiGetTextDimensions(gui,result..glyph.."...")>width then break end
        result=result..glyph
    end
    return result.."..."
end
function hud.name(gui,value,width)
    return fit(gui,value,width,64)
end

function hud.line(gui,value,width)
    return fit(gui,value,width,256)
end

return hud
