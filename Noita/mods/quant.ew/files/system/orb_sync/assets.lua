-- Build *virtual* local XML only. Loading an already discovered vanilla
-- orb directly can omit the ItemComponent before Lua ever sees the entity.
-- Keep the game-provided visuals, action data, hitbox and pickup script.
-- Let the game resolve Base overrides, without changing the original files.
local M={}
local catalog=dofile_once("mods/quant.ew/files/system/orb_sync/catalog.lua")
local base="data/entities/items/orbs/orb_base.xml"
local private_base=catalog.virtual.."orb_base.xml"

local function edit(node)
    for i=#node.children,1,-1 do
        local v=node.children[i]
        if v.name=="OrbComponent"
            or (v.name=="LuaComponent" and v:get("script_source_file")=="data/scripts/items/orb_init.lua") then
            node:remove_child_at(i)
        elseif v.name=="ItemComponent" then
            v:set("enable_orb_hacks",false)
        elseif v.name=="Base" and v:get("file")==base then
            v:set("file",private_base)
            edit(v)
        end
    end
end

function M.prepare()
    local nxml=dofile_once("mods/quant.ew/files/lib/nxml.lua")
    local function convert(source,target)
        if not ModDoesFileExist(source) then return end
        local root=nxml.parse_file(source)
        if not root or root.name~="Entity" then return end
        edit(root)
        ModTextFileSetContent(target,nxml.tostring(root))
        return true
    end
    if not convert(base,private_base) then return end
    for n=0,13 do
        local file=catalog.path(n)
        if file then
            local ok,ready=pcall(convert,file,catalog.copy_path(n))
            if ok then catalog.prepared[n]=ready
            else print("EW orb: incompatible local XML",file,tostring(ready)) end
        end
    end
end
return M
