-- Cosmetics only. The named protocol never affects native EW RPC numbering,
-- inventory, health, deaths, effects or peer-owned gameplay components.
local A=dofile_once("mods/quant.ew/files/system/custom_skins/assets.lua")
local cos=dofile_once("mods/quant.ew/files/system/player/player_cosmetics.lua")
local M={}
local ROOT="mods/quant.ew/files/system/player/tmp/"
local KEY="foxy.ew.skin.v1."
local MAX_PEERS,MAX_LAYERS,MAX_CHILDREN=32,24,12
local local_assets,local_asset_ids,local_bytes,local_pixels={}, {},0,0
local peers={}
local generations={}
local session_bytes,session_pixels=0,0
local epoch=tostring(os.time()).."_"..tostring(math.floor(os.clock()*100000))
local local_body,spawn_frame,last_state,last_signature,serial,next_poll=nil,0,nil,nil,0,0
local local_palette=false
local baseline={}
local outgoing={}
local local_announced={}
local direct,last_target,sent_direct={},nil,false
local referenced={}
local function advertise(state)
    -- Only current, actually displayable layers belong in the catalogue.
    -- A stale request cannot expose a removed or rejected attachment.
    referenced={}
    local function include(layers)
        for _,layer in ipairs(layers) do referenced[layer.id]=true end
    end
    include(state.layers)
    for _,child in ipairs(state.children) do include(child.layers) end
    for i=1,#local_assets do
        outgoing[i]=referenced[i] and not local_announced[i] or nil
        for _,q in pairs(direct) do
            if not referenced[i] or outgoing[i] then q[i]=nil end
        end
    end
    outgoing.state=true
end
local last_reply={}
local function send_skin(peer,key,data)
    if key=="asset" and net.send_skin_asset then return net.send_skin_asset(peer,data) end
    if peer then
        if not net.send_to_peer then return false end
        return net.send_to_peer(peer,KEY..key,data,true)
    end
    net.send(KEY..key,data,true)
end
local last_state_turn=false
local seen_epochs={}
local get=ComponentGetValue2
local function alive(e) return e and e~=0 and EntityGetIsAlive(e) end
local function flag(e,t) return EntityHasTag(e,t) end
local function body_ok(p)
    local e=p and p.entity
    return alive(e) and not p.currently_polymorphed and not flag(e,"ew_notplayer") and not flag(e,"heart_statue")
        and not flag(e,"polymorphed") and not flag(e,"polymorphed_player")
end
local function active() return ctx.ready and not ctx.run_ended and ctx.my_player~=nil end
local function num(v,a,b,i) return A.number(v,a,b,i) end
local function bool(v) return A.boolean(v) end
local function str(v) return A.name(v) end
local function safeget(c,k)
    if not c or c==0 then return end
    local ok,v=pcall(get,c,k);if ok then return v end
end
local function all(e,t) if not alive(e) then return {} end return EntityGetComponentIncludingDisabled(e,t) or {} end
local function find(e,t,tag)
    if not alive(e) then return end
    -- An explicit nil is invalid. The empty string is a real tag filter,
    -- so it also misses native arms and InheritTransform components.
    if not tag then return (EntityGetComponentIncludingDisabled(e,t) or {})[1] end
    local c=EntityGetFirstComponentIncludingDisabled(e,t,tag)
    return c and c~=0 and c or nil
end
local function arm(e)
    for _,c in ipairs(EntityGetAllChildren(e) or {}) do if EntityGetName(c)=="arm_r" then return c end end
end
local function body_sprite(e)
    return find(e,"SpriteComponent","lukki_disable") or find(e,"SpriteComponent","character") or find(e,"SpriteComponent")
end
local tagroles={amulet="player_amulet",gem="player_amulet_gem",hat="player_hat",crown="player_hat2",shadow="player_hat2_shadow"}
local known={body=true,arm=true,lukki=true,amulet=true,gem=true,hat=true,crown=true,shadow=true,extra=true}
local function native_sprite(path)
    return type(path)=="string" and path:match("^mods/quant%.ew/files/system/player/tmp/")~=nil
end
local function item(path,force)
    if not path or native_sprite(path) then return end
    local id=local_asset_ids[path]
    if id then if force or id.modified then return id.id end return end
    local a,modified,pixels=A.local_asset(path)
    if not a or not force and not modified then return end
    local bytes=#a.image+(a.hot and #a.hot or 0)
    if #local_assets>=A.MAX_ASSETS or local_bytes+bytes>A.MAX_BUNDLE or local_pixels+pixels>A.MAX_PIXELS then return end
    id=#local_assets+1;local_assets[id]=a;local_asset_ids[path]={id=id,modified=modified}
    local_bytes=local_bytes+bytes;local_pixels=local_pixels+pixels
    return id
end
local function modified(c,expected)
    local path=safeget(c,"image_file")
    if type(path)~="string" or path=="" or native_sprite(path) then return false end
    -- A replacement path alone is enough to preserve a locally installed mod
    -- even if it uses an unsupported art format; unsupported peers fall back.
    if path~=expected then return true end
    local _,changed=A.local_asset(path)
    return changed==true
end
local function has_custom_body(e)
    local b=body_sprite(e);local a=find(arm(e),"SpriteComponent")
    return modified(b,"data/enemies_gfx/player.xml") or modified(a,"data/enemies_gfx/player_arm.xml")
end
local props={offset_x={-128,128},offset_y={-128,128},alpha={0,1},z_index={-3,3},special_scale_x={-4,4},special_scale_y={-4,4}}
local prop_bool={"visible","emissive","additive","has_special_scale","smooth_filtering","update_transform","update_transform_rotation"}
local function sanitize_props(src)
    if type(src)~="table" then return end
    local out={}
    for k,l in pairs(props) do
        if src[k]~=nil then local v=num(src[k],l[1],l[2]);if v==nil then return end;out[k]=v end
    end
    for _,k in ipairs(prop_bool) do
        if src[k]~=nil then local v=bool(src[k]);if v==nil then return end;out[k]=v end
    end
    if src.enabled~=nil then out.enabled=bool(src.enabled);if out.enabled==nil then return end end
    if src.anim~=nil and src.anim~="" then out.anim=str(src.anim);if not out.anim then return end end
    return out
end
local function capture_props(c)
    local src={}
    for k,l in pairs(props) do local v=num(safeget(c,k),l[1],l[2]);if v~=nil then src[k]=v end end
    for _,k in ipairs(prop_bool) do local v=bool(safeget(c,k));if v~=nil then src[k]=v end end
    src.enabled=ComponentGetIsEnabled(c)
    local a=str(safeget(c,"rect_animation"));if a then src.anim=a end
    return src
end
local function capture_layer(c,role,force)
    if not c or c==0 or safeget(c,"is_text_sprite")==true or safeget(c,"ui_is_parent")==true then return end
    local id=item(safeget(c,"image_file"),force)
    if not id then return end
    local p=capture_props(c)
    -- Avoid streaming walk/run animation every frame; native animator drives
    -- the remote character sprite. Static visual children keep their animation.
    if role~="child" then p.anim=nil end
    return {role=role,id=id,p=p}
end
local only_visual={SpriteComponent=true,InheritTransformComponent=true,VerletPhysicsComponent=true,SpriteStainsComponent=true}
local cloth_nums={num_points={2,180,true},width={1,20,true},resting_distance={0.05,16},stiffness={0,2},velocity_dampening={0,1},
    mass_min={0.03,2},mass_max={0.03,2},cloth_sprite_z_index={-3,3},cloth_color={0,4294967295,true},cloth_color_edge={0,4294967295,true}}
local function sanitize_cloth(v)
    if v==false or v==nil then return false end
    if type(v)~="table" then return end
    local out={}
    for k,l in pairs(cloth_nums) do
        if v[k]~=nil then
            local x=num(v[k],l[1],l[2],l[3]);if not x then return end;out[k]=x
        end
    end
    if not out.num_points or not out.width or out.num_points>180 or out.width>20 then return end
    for _,k in ipairs({"simulate_wind","constrain_stretching","pixelate_sprite_transforms"}) do
        if v[k]~=nil then local x=bool(v[k]);if x==nil then return end;out[k]=x end
    end
    out.cloth=bool(v.cloth);if out.cloth==nil then return end
    return out
end
local function local_cloth(c)
    if not c then return false end
    local v={}
    for k,l in pairs(cloth_nums) do
        local x=safeget(c,k)
        if (k=="cloth_color" or k=="cloth_color_edge") and type(x)=="number" and x<0 then x=x+4294967296 end
        x=num(x,l[1],l[2],l[3]);if x~=nil then v[k]=x end
    end
    for _,k in ipairs({"simulate_wind","constrain_stretching","pixelate_sprite_transforms"}) do v[k]=bool(safeget(c,k)) end
    v.cloth=(v.width or 1)>1
    return sanitize_cloth(v)
end
local function capture_child(e,c,force)
    if not alive(c) or flag(c,"perk_entity") or flag(c,"ew_peer") or flag(c,"heart_statue") then return end
    local nm=EntityGetName(c) or ""
    if nm=="arm_r" or nm=="cursor" or nm=="notcursor" or nm:match("^inventory") or nm:match("^ew_") then return end
    local pa=find(c,"InheritTransformComponent")
    if not pa then return end -- Check it before caching any graphic.
    local comps=EntityGetAllComponents(c) or {}
    if #comps>40 or #(EntityGetAllChildren(c) or {})>0 then return end
    local has_custom=false
    for _,x in ipairs(comps) do
        if not only_visual[ComponentGetTypeName(x)] then return end
    end
    local layers={}
    for _,x in ipairs(all(c,"SpriteComponent")) do
        if #layers>=12 then return end
        local l=capture_layer(x,"child",force)
        if l then layers[#layers+1]=l;has_custom=true end
    end
    local vc=find(c,"VerletPhysicsComponent")
    local cloth=vc and local_cloth(vc) or false
    local filename=EntityGetFilename and EntityGetFilename(c) or ""
    if not force and not has_custom and not (cloth and A.path_ok(filename) and filename:match("^mods/") and not filename:match("^mods/quant%.ew/")) then return end
    if #layers==0 and not cloth then return end
    local htag=str(safeget(pa,"parent_hotspot_tag"))
    local hn
    if htag then
        local h=find(e,"HotspotComponent",htag)
        if h then hn=str(safeget(h,"sprite_hotspot_name")) end
    end
    -- types::xform is a five-value field, not a component subobject.
    local xx,yy=ComponentGetValue2(pa,"Transform")
    local x,y=num(xx,-64,64) or 0,num(yy,-64,64) or 0
    return {layers=layers,cloth=cloth,hotspot=hn or false,x=x,y=y,only_position=bool(safeget(pa,"only_position")) or false}
end
local function capture(e,custom)
    local state={custom=custom,layers={},children={}}
    local b=body_sprite(e);local l=find(e,"SpriteComponent","lukki_enable");local a=find(arm(e),"SpriteComponent")
    local used={}
    local function add(c,r,force)
        if not c or used[c] then return end;used[c]=true
        -- Omitted jewelry is hidden by the receiver and is re-advertised
        -- if enabled later. Keep both main body animation sets available.
        if tagroles[r] and not ComponentGetIsEnabled(c) then return end
        if #state.layers>=MAX_LAYERS then return end
        local z=capture_layer(c,r,force)
        if z then state.layers[#state.layers+1]=z end
    end
    if custom then add(b,"body",true);add(l,"lukki",true);add(a,"arm",true)
    else used[b or -1]=true;used[l or -2]=true;used[a or -3]=true end
    for role,tag in pairs(tagroles) do add(find(e,"SpriteComponent",tag),role,custom) end
    for _,c in ipairs(all(e,"SpriteComponent")) do
        if ComponentHasTag(c,"character") or A.path_ok(safeget(c,"image_file")) and safeget(c,"image_file"):match("^mods/") then
            add(c,"extra",custom and ComponentHasTag(c,"character"))
        end
    end
    for _,c in ipairs(EntityGetAllChildren(e) or {}) do
        if #state.children>=MAX_CHILDREN then break end
        local data=capture_child(e,c,custom)
        if data then state.children[#state.children+1]=data end
    end
    -- Failing to acquire the main replacement must not hide a valid EW body or cape.
    if custom then
        local found=false
        for _,q in ipairs(state.layers) do if q.role=="body" then found=true;break end end
        if not found then return capture(e,false) end
    end
    return state
end
local function stable(value)
    if type(value)~="table" then return type(value)..":"..tostring(value) end
    local keys={};for k in pairs(value) do keys[#keys+1]=k end
    table.sort(keys,function(a,b)return tostring(a)<tostring(b) end)
    local out={"{"};for _,k in ipairs(keys) do out[#out+1]=stable(k);out[#out+1]=stable(value[k]) end
    out[#out+1]="}";return table.concat(out,"|")
end
local function sanitize_layer(v,child)
    if type(v)~="table" or (child and v.role~="child" or not child and not known[v.role]) then return end
    local id=num(v.id,1,A.MAX_ASSETS,true)
    local p=sanitize_props(v.p);if not id or not p then return end
    return {role=v.role,id=id,p=p}
end
local function sanitize_state(s)
    if type(s)~="table" or type(s.custom)~="boolean" or not A.array(s.layers,MAX_LAYERS) or not A.array(s.children,MAX_CHILDREN) then return end
    local res={custom=s.custom,layers={},children={}}
    local seen={}
    local count,points=#s.layers,0
    for _,l in ipairs(s.layers) do
        local z=sanitize_layer(l,false);if not z or z.role~="extra" and seen[z.role] then return end
        if not s.custom and (z.role=="body" or z.role=="arm" or z.role=="lukki") then return end
        seen[z.role]=true;res.layers[#res.layers+1]=z
    end
    if s.custom and not seen.body then return end
    for _,c in ipairs(s.children) do
        if type(c)~="table" or not A.array(c.layers,12) then return end
        local z={layers={},cloth=sanitize_cloth(c.cloth),x=num(c.x,-64,64),y=num(c.y,-64,64),only_position=bool(c.only_position)}
        if z.cloth==nil or z.x==nil or z.y==nil or z.only_position==nil then return end
        if c.hotspot~=false then z.hotspot=str(c.hotspot);if not z.hotspot then return end else z.hotspot=false end
        for _,l in ipairs(c.layers) do local x=sanitize_layer(l,true);if not x then return end;z.layers[#z.layers+1]=x end
        count=count+#z.layers;points=points+(z.cloth and z.cloth.num_points or 0)
        if count>48 or points>1024 or #z.layers==0 and not z.cloth then return end
        res.children[#res.children+1]=z
    end
    return res
end
local function peer_id(peer) return type(peer)=="string" and #peer==16 and peer:match("^%x+$") and peer~=ctx.my_id end
local function peer_data(peer,ep)
    if not active() or not peer_id(peer) or type(ep)~="string" or #ep>40 or not ep:match("^[%d_]+$") then return end
    local p=ctx.players and ctx.players[peer];if not p or p.dc then return end
    local r=peers[peer]
    if r and r.epoch~=ep then
        -- A new process may adopt a new epoch only after the previous replica
        -- disconnected. Never accept bytes from an already retired epoch.
        if not r.disconnected or seen_epochs[peer] and seen_epochs[peer][ep] then return end
        r=nil
    end
    if not r then
        local count=0;for _ in pairs(generations) do count=count+1 end
        if not generations[peer] and count>=MAX_PEERS or (generations[peer] or 0)>=4 then return end
        generations[peer]=(generations[peer] or 0)+1
        seen_epochs[peer]=seen_epochs[peer] or {};seen_epochs[peer][ep]=true
        r={epoch=ep,assets={},pixels=0,bytes=0,serial=0};peers[peer]=r
    end
    r.disconnected=false
    return r
end
local function set_props(e,c,p,anim)
    if not c or c==0 then return end
    for k in pairs(props) do if p[k]~=nil then pcall(ComponentSetValue2,c,k,p[k]) end end
    for _,k in ipairs(prop_bool) do if p[k]~=nil then pcall(ComponentSetValue2,c,k,p[k]) end end
    if anim and p.anim then pcall(ComponentSetValue2,c,"rect_animation",p.anim) end
    if p.enabled~=nil then pcall(EntitySetComponentIsEnabled,e,c,p.enabled) end
end
local function restore(r,peer)
    if not r then return end
    if r.applied and alive(r.applied.entity) then
        for _,x in ipairs(r.applied.backups) do
            if alive(x.ent) and x.c and x.c~=0 and ComponentGetTypeName(x.c)=="SpriteComponent" then
                ComponentSetValue2(x.c,"image_file",x.image)
                set_props(x.ent,x.c,x.p,false)
                if EntityRefreshSprite then pcall(EntityRefreshSprite,x.ent,x.c) end
            end
        end
        for _,x in ipairs(r.applied.added) do
            if alive(x.ent) and x.c and x.c~=0 then EntityRemoveComponent(x.ent,x.c) end
        end
        for _,c in ipairs(r.applied.children) do if alive(c) then EntityKill(c) end end
    end
    r.applied=nil
    if ctx.foxy_skin_cape then ctx.foxy_skin_cape[peer]=nil end
end
local function all_assets(r,s)
    for _,l in ipairs(s.layers) do if not r.assets[l.id] then return false end end
    for _,c in ipairs(s.children) do for _,l in ipairs(c.layers) do if not r.assets[l.id] then return false end end end
    return true
end
local function target(e,role)
    if role=="body" then return e,body_sprite(e) end
    if role=="lukki" then return e,find(e,"SpriteComponent","lukki_enable") end
    if role=="arm" then local a=arm(e);return a,find(a,"SpriteComponent") end
    if tagroles[role] then return e,find(e,"SpriteComponent",tagroles[role]) end
end
local function add_sprite(e,path,l,tag)
    local data={image_file=path,_tags=tag,kill_entity_after_finished=false,never_ragdollify_on_death=true}
    if l.p.anim then data.rect_animation=l.p.anim end
    local c=EntityAddComponent2(e,"SpriteComponent",data)
    if c and c~=0 then set_props(e,c,l.p,true) end
    return c
end
local function apply_child(e,peer,r,a,index,desc)
    local name="ew_foxy_skin_ornament_"..index
    local c=EntityCreateNew(name);if not c or c==0 then return end
    a.children[#a.children+1]=c
    EntityAddChild(e,c);util.make_ephemerial(c)
    local hot=""
    if desc.hotspot then
        hot="foxy_skin_hotspot_"..index
        local h=EntityAddComponent2(e,"HotspotComponent",{_tags=hot,sprite_hotspot_name=desc.hotspot})
        if h and h~=0 then a.added[#a.added+1]={ent=e,c=h} end
    end
    local inh=EntityAddComponent2(c,"InheritTransformComponent",{parent_hotspot_tag=hot,only_position=desc.only_position})
    if inh and inh~=0 then
        ComponentSetValue2(inh,"Transform",desc.x,desc.y,1,1,0)
    end
    for _,l in ipairs(desc.layers) do add_sprite(c,r.assets[l.id],l,"foxy_skin_layer") end
    if desc.cloth then
        local v={}
        for k,x in pairs(desc.cloth) do if k~="cloth" then v[k]=x end end
        -- Visual-only cloth, no cells, no weapon/joint/effect components.
        v.collide_with_cells=false;v.stain_cells_probability=0
        -- EntityAddComponent2 enum assignment accepts the enum string in
        -- Noita Lua. If a build rejects it, keep the static sprite attachment.
        if desc.cloth.cloth then v.type="CLOTH" end
        pcall(EntityAddComponent2,c,"VerletPhysicsComponent",v)
    end
end
local function apply(peer,r)
    local p=ctx.players[peer]
    if not body_ok(p) or p.dc or not r.state then
        restore(r,peer);return
    end
    local e=p.entity
    if not all_assets(r,r.state) then return end
    if r.applied and r.applied.entity==e and r.applied.serial==r.serial then return end
    restore(r,peer)
    local s=r.state
    local a={entity=e,serial=r.serial,backups={},added={},children={}}
    r.applied=a
    local slots={}
    for _,l in ipairs(s.layers) do
        local ent,c=target(e,l.role)
        if c then
            a.backups[#a.backups+1]={ent=ent,c=c,image=safeget(c,"image_file"),p=capture_props(c)}
            ComponentSetValue2(c,"image_file",r.assets[l.id])
            set_props(ent,c,l.p,false)
            if EntityRefreshSprite then pcall(EntityRefreshSprite,ent,c) end
        elseif l.role=="extra" or tagroles[l.role] then
            local tag="character,foxy_skin_layer"..(tagroles[l.role] and ","..tagroles[l.role] or "")
            c=add_sprite(e,r.assets[l.id],l,tag)
            if c and c~=0 then a.added[#a.added+1]={ent=e,c=c} end
        end
        slots[l.role]=true
    end
    if s.custom then
        -- Only remove EW's generated cape; any original remote cosmetic
        -- attachment below is replicated separately, never spawned by path.
        ctx.foxy_skin_cape[peer]=true
        for _,c in ipairs(EntityGetAllChildren(e) or {}) do if EntityGetName(c)=="cape" then EntityKill(c) end end
        -- Local skin may explicitly omit default jewelry. Don't let a
        -- receiver's settings force those vanilla ornaments back on.
        for role,tag in pairs(tagroles) do
            if not slots[role] then
                local c=find(e,"SpriteComponent",tag)
                if c then
                    a.backups[#a.backups+1]={ent=e,c=c,image=safeget(c,"image_file"),p=capture_props(c)}
                    EntitySetComponentIsEnabled(e,c,false)
                end
            end
        end
    end
    for i,c in ipairs(s.children) do apply_child(e,peer,r,a,i,c) end
end
net.net_handling.mod[KEY.."asset"]=function(peer,v)
    if not active() or type(v)~="table" then return end
    local r=peer_data(peer,v.epoch);local id=num(v.id,1,A.MAX_ASSETS,true)
    if not r or not id or r.assets[id] or type(v.data)~="table" or type(v.data.image)~="string"
        or #v.data.image>A.MAX_BUNDLE or v.data.hot~=false and type(v.data.hot)~="string" then return end
    local bytes=#v.data.image+(type(v.data.hot)=="string" and #v.data.hot or 0)
    if r.bytes+bytes>A.MAX_BUNDLE or session_bytes+bytes>24*1024*1024 or session_pixels>=96*1024*1024 then return end
    -- Cap rejected asset validation as well as accepted asset count.
    local now=GameGetFrameNum()
    if not r.rate_frame or now-r.rate_frame>=60 then r.rate_frame=now;r.rate=0 end
    if r.rate>=8 then return end
    r.rate=r.rate+1
    local path,pixels,clean_bytes=A.store(peer,v.epoch,id,v.data,math.min(A.MAX_PIXELS-r.pixels,96*1024*1024-session_pixels))
    if path then
        r.assets[id]=path;r.pixels=r.pixels+pixels;r.bytes=r.bytes+clean_bytes
        session_bytes=session_bytes+clean_bytes;session_pixels=session_pixels+pixels
        if r.state then apply(peer,r) end
    end
end
net.net_handling.mod[KEY.."state"]=function(peer,v)
    if not active() or type(v)~="table" then return end
    local r=peer_data(peer,v.epoch);local rev=num(v.serial,1,100000000,true)
    if not r or not rev or rev<=r.serial then return end
    local now=GameGetFrameNum()
    if r.last_state_frame and now-r.last_state_frame<5 then return end
    local s=sanitize_state(v.state);if not s then return end
    r.last_state_frame=now;r.serial=rev;r.state=s
    r.missing_request=v.missing_request==true
    apply(peer,r)
end
-- A welcome advertises one shared manifest. Requests have their own bounded,
-- per-recipient worklists and can never republish an asset to the entire lobby.
local function replies(peer)
    local queue=direct[peer]
    if queue then return queue end
    local count=0
    for target in pairs(direct) do
        if not ctx.players[target] or ctx.players[target].dc then
            direct[target]=nil;last_reply[target]=nil
        else
            count=count+1
        end
    end
    if count>=MAX_PEERS then return end
    queue={};direct[peer]=queue
    return queue
end
local function request_peer(peer,r)
    if r and r.missing_request and r.state then
        local missing,seen={},{}
        local function layer(l)
            if not r.assets[l.id] and not seen[l.id] then seen[l.id]=true;missing[#missing+1]=l.id end
        end
        for _,l in ipairs(r.state.layers) do layer(l) end
        for _,c in ipairs(r.state.children) do for _,l in ipairs(c.layers) do layer(l) end end
        table.sort(missing)
        send_skin(peer,"request_missing",{target=peer,epoch=r.epoch,ids=missing})
    else
        -- Legacy builds accept only the original string.
        send_skin(peer,"request",peer)
    end
end
local function can_reply(peer,now)
    if last_reply[peer] and now-last_reply[peer]<600 then return false end
    last_reply[peer]=now
    return true
end
net.net_handling.mod[KEY.."request"]=function(peer,v)
    if not active() or not peer_id(peer) or not ctx.players[peer] or ctx.players[peer].dc or v~=ctx.my_id then return end
    local now=GameGetFrameNum()
    if not last_state or not can_reply(peer,now) then return end
    local queue=replies(peer);if not queue then return end
    for i in pairs(referenced) do if not outgoing[i] then queue[i]=true end end
    queue.state=true
end
net.net_handling.mod[KEY.."request_missing"]=function(peer,v)
    if not active() or not peer_id(peer) or not ctx.players[peer] or ctx.players[peer].dc or type(v)~="table"
        or v.target~=ctx.my_id or not A.array(v.ids,A.MAX_ASSETS) then return end
    if not last_state or not can_reply(peer,GameGetFrameNum()) then return end
    local queue=replies(peer);if not queue then return end
    if v.epoch==epoch then
        for _,id in ipairs(v.ids) do
            id=num(id,1,A.MAX_ASSETS,true)
            if id and referenced[id] and not outgoing[id] then queue[id]=true end
        end
    end
    -- New epoch: send the current small state first, then the receiver can
    -- ask for exactly the required textures.
    queue.state=true
end
local function next_reply()
    local targets={}
    for target,q in pairs(direct) do
        if not ctx.players[target] or ctx.players[target].dc or not next(q) then
            direct[target]=nil
        else
            targets[#targets+1]=target
        end
    end
    if #targets==0 then return end
    table.sort(targets)
    for _,target in ipairs(targets) do
        if not last_target or target>last_target then return target end
    end
    return targets[1]
end
local function send_updates(frame)
    if not last_state or frame%36~=7 then return end
    local opt=ctx.proxy_opt or {}
    if opt.foxy_recovering or (tonumber(opt.foxy_net_pressure) or 0)>=2 then return end
    local target=next_reply()
    -- Alternate shared updates with individual replies, then rotate recipients.
    if next(outgoing) and (not target or sent_direct) then
        target=nil
    end
    local q=target and direct[target] or outgoing
    if not next(q) then return end
    sent_direct=target~=nil
    if target then last_target=target end
    local index
    for i=1,#local_assets do if q[i] then index=i;break end end
    if q.state and (not last_state_turn or not index) then
        serial=serial+1
        send_skin(target,"state",{epoch=epoch,serial=serial,state=last_state,missing_request=true})
        q.state=nil;last_state_turn=true
    elseif index then
        send_skin(target,"asset",{epoch=epoch,id=index,data=local_assets[index]})
        q[index]=nil;last_state_turn=false
        if not target then
            local_announced[index]=true
            for _,other in pairs(direct) do other[index]=nil end
        end
    end
end
ctx.foxy_skin_cape=ctx.foxy_skin_cape or {}
function M.on_world_initialized()
    ctx.foxy_skin_cape={}
    ctx.foxy_skin_reset=function(peer)
        direct[peer]=nil;last_reply[peer]=nil
        local r=peers[peer];restore(r,peer)
        if r then r.disconnected=true end
    end
end
function M.on_local_player_spawn()
    local_body=nil;spawn_frame=GameGetFrameNum();local_palette=false;next_poll=spawn_frame+3
    ctx.foxy_skin_cape[ctx.my_id]=true
end
function M.on_should_send_updates()
    -- A welcome is frequent on unstable networks. Re-advertise the compact
    -- state, not the entire texture bundle; missing textures can be requested.
    if last_state then outgoing.state=true end
end
function M.on_client_spawned(peer,p)
    if peer_id(peer) then
        local r=peers[peer]
        if r then apply(peer,r);r.request_frame=GameGetFrameNum() end
        if p then p.foxy_skin_req=GameGetFrameNum() end
        request_peer(peer,r)
    end
end
function M.on_client_polymorphed(peer,p)
    if peers[peer] then restore(peers[peer],peer) end
end
function M.on_world_update_post()
    if not active() then return end
    local now=GameGetFrameNum();local p=ctx.my_player
    if body_ok(p) then
        local e=p.entity
        if local_body~=e or now>=next_poll then
            if local_body~=e then
                local_body=e;local_palette=false
                ctx.foxy_skin_cape[ctx.my_id]=true
                -- A freshly spawned body may be modified by callbacks registered
                -- after EW. Allow those callbacks to finish before coloring.
                next_poll=now+3;spawn_frame=now
            elseif now>=spawn_frame+3 then
                next_poll=now+45
                local custom=has_custom_body(e)
                if custom and local_palette then
                    for _,rec in ipairs(baseline) do
                        if alive(rec.e) and native_sprite(safeget(rec.c,rec.field)) then
                            pcall(ComponentSetValue2,rec.c,rec.field,rec.value)
                        end
                    end
                    for _,child in ipairs(EntityGetAllChildren(e) or {}) do
                        if EntityGetName(child)=="cape" and EntityGetFilename and native_sprite(EntityGetFilename(child)) then EntityKill(child) end
                    end
                    local_palette=false
                end
                if not custom and not local_palette then
                    baseline={}
                    local function remember(ent,c,field)
                        local v=safeget(c,field)
                        if v and not native_sprite(v) then baseline[#baseline+1]={e=ent,c=c,field=field,value=v} end
                    end
                    remember(e,body_sprite(e),"image_file")
                    remember(e,find(e,"SpriteComponent","lukki_enable"),"image_file")
                    remember(arm(e),find(arm(e),"SpriteComponent"),"image_file")
                    remember(e,find(e,"DamageModelComponent"),"ragdoll_filenames_file")
                    cos.player_cosmetics(e);cos.player_color(e);local_palette=true
                end
                local state=capture(e,custom)
                -- If unsupported main asset, send accessories only.
                if not state.custom then
                    local keep={};for _,l in ipairs(state.layers) do if l.role~="body" and l.role~="arm" and l.role~="lukki" then keep[#keep+1]=l end end
                    state.layers=keep
                end
                local signature=stable(state)
                if signature~=last_signature then
                    last_signature=signature;last_state=state
                    advertise(state)
                end
                ctx.foxy_skin_cape[ctx.my_id]=custom or nil
            end
        end
    end
    send_updates(now)
    if now%30==5 then
        for peer,r in pairs(peers) do
            local pp=ctx.players[peer]
            if not pp or pp.dc then
                if not r.disconnected then restore(r,peer);r.disconnected=true end
            else
                apply(peer,r)
                if r.state and not all_assets(r,r.state) and (not r.request_frame or now-r.request_frame>=1200) then
                    r.request_frame=now;request_peer(peer,r)
                end
            end
        end
        -- Older/mixed peers simply never reply. Retry absence slowly.
        for peer,pp in pairs(ctx.players) do
            if peer_id(peer) and not pp.dc and not peers[peer] and (not pp.foxy_skin_req or now-pp.foxy_skin_req>=1800) then
                pp.foxy_skin_req=now;send_skin(peer,"request",peer)
            end
        end
    end
end
return M
