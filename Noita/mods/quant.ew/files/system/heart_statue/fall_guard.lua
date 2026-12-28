-- Owner-only heart safety: never infer a "bad fall" from depth or distance alone.
-- Only intervene when streaming explicitly reports missing terrain, a swept
-- path crosses a loaded solid platform, or a suspended heart needs stabilization.
local M={}
local function valid(x,y)
    return type(x)=="number" and type(y)=="number" and x==x and y==y and math.abs(x)<1000000 and math.abs(y)<1000000
end

local function pos(x,y) return {x=x,y=y} end
local function fix(s,p,reason)
    local repeat_count=0
    local prev=s.recovery
    if prev and (prev.p.x-p.x)^2+(prev.p.y-p.y)^2<=32^2 and s.samples-prev.at<=180 then
        repeat_count=math.min(5,prev.count+1)
    end
    s.recovery={p=p,at=s.samples,count=repeat_count}
    -- First valid recovery releases promptly. Repeated corrections near the
    -- same place mean streaming/physics is oscillating: require a longer
    -- uninterrupted loaded corridor before releasing the real body again.
    s.hold={p=p,reason=reason,ready=0,required=3*2^repeat_count}
    s.last=p
    return s,p,reason,true,repeat_count
end

-- ready(x,y) verifies the heart footprint and its immediate next corridor;
-- swept_ready verifies the whole segment. A nil/unknown result is not proof
-- of an unloaded chunk or solid collision. Ray returns true only for a hit.
function M.step(s,item,x,y,held,ready,swept_ready,ray)
    if held or not valid(x,y) then return nil end
    if not s or s.item~=item then s={item=item,origin=pos(x,y),samples=0} end
    s.samples=s.samples+1
    if s.hold then
        local h=s.hold
        if ready(h.p.x,h.p.y)==true then h.ready=h.ready+1 else h.ready=0 end
        if h.ready>=h.required then
            s.hold=nil
            if s.recovery then s.recovery.at=s.samples end
            s.last=h.p
            return s,h.p,h.reason,false
        end
        return s,h.p,h.reason,false
    end
    local current=ready(x,y)
    if current==false then return fix(s,s.last or s.origin,"terrain_unloaded") end
    if current~=true then return s end
    if s.last then
        local old=s.last
        local dx,dy=x-old.x,y-old.y
        -- Heart can naturally traverse long caves/shafts. Check only a downward
        -- sweep between two known world positions and loaded/blocked geometry.
        if dy>8 then
            local path=swept_ready(old.x,old.y,x,y)
            if path==false then return fix(s,old,"terrain_gap") end
            if path==true and ray(old.x,old.y,x,y)==true then
                return fix(s,old,"solid_crossed")
            end
        end
    end
    s.last=pos(x,y)
    if s.recovery and (s.recovery.p.x-x)^2+(s.recovery.p.y-y)^2>64^2 then s.recovery=nil end
    return s
end

return M
