local png=dofile_once("mods/quant.ew/files/system/custom_skins/png.lua")
local nxml=dofile_once("mods/quant.ew/files/lib/nxml.lua")
local M={MAX_ASSETS=48,MAX_BUNDLE=768*1024,MAX_PIXELS=8*1024*1024}
local ROOT="mods/quant.ew/files/system/player/tmp/"
local MAX_XML=64*1024
local function path_ok(p)
    if type(p)~="string" or #p>220 or not p:match("^[%w_%. /%-]+$") or p:find("//",1,true) then return false end
    for v in p:gmatch("[^/]+") do if v=="." or v==".." then return false end end
    return (p:match("^data/") or p:match("^mods/[%w_%.%-]+/")) and (p:match("%.xml$") or p:match("%.png$"))
end
M.path_ok=path_ok
local function read(p,max)
    local f=io.open(p,"rb");if not f then return end
    local s=f:read(max+1);f:close()
    if type(s)=="string" and #s<=max then return s end
end
local workshop_roots
local function build_workshop_roots()
    local roots={}
    -- Fixed Steam-library-relative layout; no shell execution, never read a
    -- path supplied by another peer. Mod IDs come from local workshop metadata.
    local steam="../../workshop/"
    local manifest=read(steam.."appworkshop_881100.acf",2*1024*1024) or ""
    local seen={}
    for id in manifest:gmatch('"(%d+)"%s*{') do
        if #id<=20 and not seen[id] then
            seen[id]=true
            local base=steam.."content/881100/"..id.."/"
            local mod=read(base.."mod_id.txt",128)
            mod=mod and mod:match("^%s*([%w_%.%-]+)%s*$")
            if mod and mod~="." and mod~=".." then roots[mod]=base end
        end
    end
    return roots
end
local function physical(p,max)
    local x=read(p,max)
    if x then return x end
    local id,file=p:match("^mods/([^/]+)/(.+)$")
    if id then
        workshop_roots=workshop_roots or build_workshop_roots()
        if workshop_roots[id] then return read(workshop_roots[id]..file,max) end
    end
end
local wak_index
local function little32(s,p)
    local a,b,c,d=s:byte(p,p+3)
    if not d then return end
    return a+b*256+c*65536+d*16777216
end
local function wak_read(p,max)
    if not p:match("^data/") then return end
    local f=io.open("data/data.wak","rb");if not f then return end
    if not wak_index then
        local hdr=f:read(16);local count=hdr and little32(hdr,5)
        local endidx=hdr and little32(hdr,9)
        wak_index={}
        if not count or count>100000 or not endidx or endidx>16*1024*1024 then f:close();return end
        local raw=f:read(endidx-16)
        local i=1
        if raw then
            for _=1,count do
                local off,len,nm=little32(raw,i),little32(raw,i+4),little32(raw,i+8)
                if not nm or nm>1024 or i+11+nm>#raw or off<endidx then break end
                local path=raw:sub(i+12,i+11+nm)
                if path_ok(path) and len<=png.MAX_BYTES then wak_index[path]={off,len} end
                i=i+12+nm
            end
        end
    end
    local loc=wak_index[p];local s
    if loc and loc[2]<=max and f:seek("set",loc[1]) then s=f:read(loc[2]);if s and #s~=loc[2] then s=nil end end
    f:close();return s
end
local function active_mods() return ModGetActiveModIDs and ModGetActiveModIDs() or {} end
local function get_local(p)
    if not path_ok(p) then return end
    local is_png=p:match("%.png$")
    local max=is_png and png.MAX_BYTES or MAX_XML
    local function valid(s)
        return type(s)=="string" and #s<=max and (is_png and s:sub(1,8)=="\137PNG\r\n\26\n" or not is_png and s:match("^%s*<"))
    end
    -- The VFS resolves enabled mods and appended data files. Some Noita
    -- builds expose only text through ModTextFileGetContent, hence the local
    -- binary fallback below (including Steam Workshop).
    -- The in-game text API raises a visible Lua error for binary PNGs,
    -- even inside pcall. Resolve those using the physical/Workshop/WAK
    -- lookup below; only pass XML through the text API.
    if not is_png and ModTextFileGetContent and (not ModDoesFileExist or ModDoesFileExist(p)) then
        local ok,s=pcall(ModTextFileGetContent,p)
        if ok and valid(s) then return s end
    end
    if p:match("^data/") then
        local mods=active_mods()
        for i=#mods,1,-1 do
            local id=mods[i]
            if type(id)=="string" and id:match("^[%w_%.%-]+$") and id~="." and id~=".." and id~="quant.ew" then
                local s=physical("mods/"..id.."/"..p,max);if valid(s) then return s end
            end
        end
    else
        local id=p:match("^mods/([^/]+)/")
        if id~="quant.ew" and ModIsEnabled and not ModIsEnabled(id) then return end
    end
    local s=physical(p,max);if valid(s) then return s end
    s=wak_read(p,max);if valid(s) then return s end
end
M.get_local=get_local
local function number(v,lo,hi,integral)
    v=tonumber(v)
    if v and v==v and v>=lo and v<=hi and (not integral or v%1==0) then return v end
end
M.number=number
local function name(v)
    if type(v)=="string" and #v>0 and #v<=64 and v:match("^[%w_%.%- ]+$") then return v end
end
M.name=name
local function boolean(v)
    if v==true or v==1 or v=="1" then return true end
    if v==false or v==0 or v=="0" then return false end
end
M.boolean=boolean
local function array(t,max)
    if type(t)~="table" or #t>max then return false end
    local n=0
    for k in pairs(t) do n=n+1;if n>max or type(k)~="number" or k%1~=0 or k<1 or k>#t then return false end end
    return n==#t
end
M.array=array
local function fields(src,defs)
    if type(src)~="table" then return end
    local res={}
    for k,lim in pairs(defs) do
        if src[k]~=nil then
            local value
            if lim=="name" then value=name(src[k])
            elseif lim=="bool" then value=boolean(src[k]);if value~=nil then value=value and 1 or 0 end
            elseif lim=="hex" then if type(src[k])=="string" and #src[k]>=1 and #src[k]<=8 and src[k]:match("^%x+$") then value=src[k] end
            else value=number(src[k],lim[1],lim[2],lim[3]) end
            if value==nil then return end
            res[k]=value
        end
    end
    return res
end
local sprite_defs={offset_x={-128,128},offset_y={-128,128},default_animation="name"}
local anim_defs={name="name",next_animation="name",pos_x={0,1024,true},pos_y={0,1024,true},frame_width={1,256,true},frame_height={1,256,true},
    frame_count={1,256,true},frames_per_row={1,256,true},frame_wait={0.001,60},loop="bool",shrink_by_one_pixel="bool",has_offset="bool",offset_x={-128,128},offset_y={-128,128}}
local hot_defs={name="name",color="hex"}
local function sanitize_desc(d,w,h,has_hot)
    if d==false then return false end
    if type(d)~="table" or not array(d.anim,96) or not array(d.hot,32) then return end
    local a=fields(d.attr,sprite_defs);if not a then return end
    local r={attr=a,anim={},hot={}}
    local seen={}
    for _,v in ipairs(d.anim) do
        local x=fields(v,anim_defs)
        if not x or not x.name or seen[x.name] or not x.frame_width or not x.frame_height then return end
        local n=x.frame_count or 1;local cols=x.frames_per_row or n
        -- All frames must fit the validated atlas; no invalid texture reads.
        if (x.pos_x or 0)+math.min(cols,n)*x.frame_width>w or (x.pos_y or 0)+math.ceil(n/cols)*x.frame_height>h then return end
        seen[x.name]=true;r.anim[#r.anim+1]=x
    end
    for _,v in ipairs(d.hot) do
        local x=fields(v,hot_defs)
        if not x or not x.name or not x.color or not has_hot then return end
        r.hot[#r.hot+1]=x
    end
    if #r.anim==0 or a.default_animation and not seen[a.default_animation] then return end
    return r
end
M.sanitize_desc=sanitize_desc
local local_cache={}
local function source(path)
    if not path_ok(path) then return end
    local xml,raw,hot,d,modified
    if path:match("%.xml$") then
        xml=get_local(path);if not xml then return end
        local ok,node=pcall(nxml.parse,xml)
        if not ok or not node or node.name~="Sprite" then return end
        local im=node.attr.filename
        if not im or not im:match("%.png$") then return end
        raw=get_local(im);if not raw then return end
        if node.attr.hotspots_filename and node.attr.hotspots_filename~="" then
            hot=get_local(node.attr.hotspots_filename);if not hot then return end
        end
        d={attr=node.attr,anim={},hot={}}
        for _,n in ipairs(node.children or {}) do
            if n.name=="RectAnimation" then d.anim[#d.anim+1]=n.attr
            elseif n.name=="Hotspot" then d.hot[#d.hot+1]=n.attr end
            -- Do not copy Events, scripts, nested XML or arbitrary attributes.
        end
        modified=path:match("^mods/")~=nil or xml~=wak_read(path,MAX_XML) or raw~=wak_read(im,png.MAX_BYTES)
        if hot then modified=modified or hot~=wak_read(node.attr.hotspots_filename,png.MAX_BYTES) end
    else
        raw=get_local(path);if not raw then return end
        d=false;modified=path:match("^mods/")~=nil or raw~=wak_read(path,png.MAX_BYTES)
    end
    local cleaned,w,h=png.clean(raw)
    if not cleaned then return end
    local hp,hw,hh
    if hot then hp,hw,hh=png.clean(hot);if not hp then return end end
    local desc=sanitize_desc(d,w,h,hp~=nil)
    if desc==nil then return end
    return {image=cleaned,hot=hp or false,desc=desc},modified,w*h+(hw or 0)*(hh or 0)
end
function M.local_asset(path)
    if not path_ok(path) or path:match("^mods/quant%.ew/") then return end
    if local_cache[path]==nil then
        local a,m,p=source(path)
        local_cache[path]=a and {a,m,p} or false
    end
    local c=local_cache[path]
    if c then return c[1],c[2],c[3] end
end
function M.clear_local_cache() local_cache={} end
local function attrs(t)
    local keys={};for k in pairs(t) do keys[#keys+1]=k end;table.sort(keys)
    local out={}
    for _,k in ipairs(keys) do out[#out+1]=" "..k..'="'..tostring(t[k])..'"' end
    return table.concat(out)
end
local function write(p,s)
    local f=io.open(p,"wb");if not f then return false end
    local ok=f:write(s);local closed=f:close()
    if not ok or not closed then os.remove(p);return false end
    return true
end
function M.store(peer,epoch,asset_id,a,pixel_budget)
    if type(peer)~="string" or #peer~=16 or not peer:match("^%x+$") or type(epoch)~="string" or #epoch>40 or not epoch:match("^[%d_]+$")
        or not number(asset_id,1,M.MAX_ASSETS,true) or type(a)~="table" or type(a.image)~="string" then return end
    local clean,w,h=png.clean(a.image);if not clean then return end
    local hot,hw,hh
    if a.hot~=false then hot,hw,hh=png.clean(a.hot);if not hot then return end end
    local pixels=w*h+(hw or 0)*(hh or 0)
    if pixels>(pixel_budget or M.MAX_PIXELS) then return end
    local desc=sanitize_desc(a.desc,w,h,hot~=nil)
    if desc==nil then return end
    local prefix=ROOT.."foxy_skin_"..peer.."_"..epoch.."_"..asset_id
    local path=prefix..".png"
    if not write(path,clean) then return end
    if hot and not write(prefix.."_hot.png",hot) then os.remove(path);return end
    if desc~=false then
        local xml={'<Sprite filename="'..path..'"',attrs(desc.attr)}
        if hot then xml[#xml+1]=' hotspots_filename="'..prefix..'_hot.png"' end
        xml[#xml+1]='>'
        for _,v in ipairs(desc.hot) do xml[#xml+1]="<Hotspot"..attrs(v).."/>" end
        for _,v in ipairs(desc.anim) do xml[#xml+1]="<RectAnimation"..attrs(v).."/>" end
        xml[#xml+1]="</Sprite>"
        path=prefix..".xml"
        if not write(path,table.concat(xml)) then os.remove(prefix..".png");os.remove(prefix.."_hot.png");return end
    end
    return path,pixels,#clean+#(hot or ""),desc
end
return M
