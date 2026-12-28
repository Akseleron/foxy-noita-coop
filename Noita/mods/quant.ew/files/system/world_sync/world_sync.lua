local world_ffi = require("noitapatcher.nsew.world_ffi")
local world = dofile_once("mods/quant.ew/files/system/world_sync/world.lua")
local rect = require("noitapatcher.nsew.rect")
local ffi = require("ffi")

-- local rpc = net.new_rpc_namespace()

--local rect_optimiser = rect.Optimiser_new()
local encoded_area = world.EncodedArea()

local world_sync = {}

-- The inbound decode used to be a per-pixel Lua/FFI loop (world.decode), which
-- is the most expensive thing on the receive path. The native implementation
-- calls the same NoitaPatcher-resolved game functions.
--
-- On by default. The setting is the way to turn it back off without shipping a
-- new build; it is read once here, so a change applies on the next game start.
-- It replaced quant.ew.rust_world_decode, which defaulted to off - a new id so
-- that value, saved by anyone who ever loaded that build, is not carried over.
local use_rust_decode = ModSettingGet("quant.ew.native_world_decode")
if use_rust_decode == nil then
    use_rust_decode = true
end
local rust_decode_ready = false

-- Number of native decode failures tolerated before giving up on it for the
-- session. A failure means the blob was rejected or the decode raised, so the
-- packet is dropped either way; falling back on the very first one would let a
-- single malformed packet silently move every later chunk onto the slow path.
local RUST_DECODE_MAX_FAILURES = 3
local rust_decode_failures = 0
local last_decoded_pixels = 0

local KEY_WORLD_FRAME = 0
local KEY_WORLD_END = 1

local CHUNK_SIZE = 128

local iter_fast = 0

local iter_slow = 0

local iter_slow_2 = 0

--[[local function do_benchmark()
    local world_ffi = require("noitapatcher.nsew.world_ffi")
    local grid_world = world_ffi.get_grid_world()
    local chunk_map = grid_world.vtable.get_chunk_map(grid_world)
    local start = GameGetRealWorldTimeSinceStarted()
    local iters = 10000
    for i=1, iters do
        world.encode_area(chunk_map, 0, 0, 128, 128, encode_area)
        -- world_ffi.get_cell(chunk_map, 0, 0)
    end
    local end_time = GameGetRealWorldTimeSinceStarted()
    local elapsed = (end_time - start) * 1000 * 1000 * 1000 / (iters * 128 * 128)
    print("Benchmark:", elapsed, "ns/pixel")
end]]

function world_sync.on_world_initialized()
    local c = 0
    while true do
        local name = CellFactory_GetName(c)
        if name == "unknown" then
            break
        end
        c = c + 1
    end
    c = c - 1
    print("Last material id: " .. c)
    world.last_material_id = c

    -- Hand the world functions NoitaPatcher resolved to ewext, so the inbound
    -- decode can run natively. If anything here fails we simply keep using the
    -- Lua decode below.
    if use_rust_decode then
        local ok, err = pcall(function()
            ewext.init_world_decode(
                tonumber(ffi.cast("intptr_t", world_ffi.get_cell)),
                tonumber(ffi.cast("intptr_t", world_ffi.chunk_loaded)),
                tonumber(ffi.cast("intptr_t", world_ffi.remove_cell)),
                tonumber(ffi.cast("intptr_t", world_ffi.construct_cell)),
                c
            )
        end)
        if ok then
            rust_decode_ready = true
            print("World decode: native")
        else
            rust_decode_ready = false
            print("World decode: falling back to Lua (" .. tostring(err) .. ")")
        end
    else
        print("World decode: Lua (disabled by setting)")
    end
    -- do_benchmark()
end

local function send_chunks(cx, cy)
    local chx, chy = cx * CHUNK_SIZE, cy * CHUNK_SIZE
    local crect = rect.Rectangle(chx, chy, chx + CHUNK_SIZE, chy + CHUNK_SIZE)
    if DoesWorldExistAt(crect.left, crect.top, crect.right, crect.bottom) then
        local area = world.encode_area(crect.left, crect.top, crect.right, crect.bottom, encoded_area)
        if area ~= nil then
            --if ctx.proxy_opt.debug then
            --     GameCreateSpriteForXFrames("mods/quant.ew/files/resource/debug/box_128x128.png", crect.left+64, crect.top + 64, true, 0, 0, 11, true)
            --end
            local str = ffi.string(area, world.encoded_size(area))
            net.proxy_bin_send(KEY_WORLD_FRAME, str)
            return true
        end
    end
end
local int = 4 -- ctx.proxy_opt.world_sync_interval
local adaptive_level, last_pressure_frame=0,0
local function sync_interval(base,pressure,frame,enabled)
    base=math.floor(tonumber(base) or 4)
    if base~=base or base<4 then base=4 elseif base>120 then base=120 end
    pressure=math.floor(tonumber(pressure) or 0)
    if pressure~=pressure or pressure<0 then pressure=0 elseif pressure>3 then pressure=3 end
    if not enabled then adaptive_level=0;last_pressure_frame=frame;return base end
    -- Drop the terrain rate immediately on congestion, but return gradually
    -- after sustained recovery to avoid rapid oscillation. Movement, actions
    -- and authoritative entity lifecycle packets are not throttled here.
    if pressure>adaptive_level then adaptive_level=pressure;last_pressure_frame=frame
    elseif pressure==adaptive_level then last_pressure_frame=frame
    elseif frame-last_pressure_frame>=300 then
        adaptive_level=math.max(pressure,adaptive_level-1);last_pressure_frame=frame
    end
    local multiplier=({1,2,3,6})[adaptive_level+1]
    return math.min(120,base*multiplier)
end
world_sync.sync_interval=sync_interval

local function get_all_chunks(ocx, ocy, pos_data, priority, give_0)
    --local grid_world = world_ffi.get_grid_world()
    --local chunk_map = grid_world.vtable.get_chunk_map(grid_world)
    --local thread_impl = grid_world.mThreadImpl
    if GameGetFrameNum() % int == 0 then
        send_chunks(ocx, ocy)
        local pri = priority
        if give_0 then
            pri = 0
        end
        net.proxy_bin_send(KEY_WORLD_END, string.char(pri) .. pos_data)
    elseif GameGetFrameNum() % int == 2 then
        if iter_fast == 0 then
            send_chunks(ocx + 1, ocy)
            send_chunks(ocx + 1, ocy + 1)
        elseif iter_fast == 1 then
            send_chunks(ocx, ocy + 1)
            send_chunks(ocx - 1, ocy + 1)
        elseif iter_fast == 2 then
            send_chunks(ocx - 1, ocy)
            send_chunks(ocx - 1, ocy - 1)
        else
            send_chunks(ocx, ocy - 1)
            send_chunks(ocx + 1, ocy - 1)
        end
        net.proxy_bin_send(KEY_WORLD_END, string.char(math.min(priority + 1, 16)) .. pos_data)
        iter_fast = iter_fast + 1
        if iter_fast == 4 then
            iter_fast = 0
        end
    elseif GameGetFrameNum() % (int * 4) == 3 then
        if iter_slow == 0 then
            send_chunks(ocx + 2, ocy - 1)
            send_chunks(ocx + 2, ocy)
            send_chunks(ocx + 2, ocy + 1)
            send_chunks(ocx + 2, ocy + 2)
        elseif iter_slow == 1 then
            send_chunks(ocx + 1, ocy + 2)
            send_chunks(ocx, ocy + 2)
            send_chunks(ocx - 1, ocy + 2)
            send_chunks(ocx - 2, ocy + 2)
        elseif iter_slow == 2 then
            send_chunks(ocx - 2, ocy + 1)
            send_chunks(ocx - 2, ocy)
            send_chunks(ocx - 2, ocy - 1)
            send_chunks(ocx - 2, ocy - 2)
        else
            send_chunks(ocx - 1, ocy - 2)
            send_chunks(ocx, ocy - 2)
            send_chunks(ocx + 1, ocy - 2)
            send_chunks(ocx + 2, ocy - 2)
        end
        net.proxy_bin_send(KEY_WORLD_END, string.char(math.min(priority + 2, 16)) .. pos_data)
        iter_slow = iter_slow + 1
        if iter_slow == 4 then
            iter_slow = 0
        end
    elseif (priority == 0 and not GameHasFlagRun("ending_game_completed")) and GameGetFrameNum() % (int * 3) == 1 then
        if iter_slow_2 == 0 then
            send_chunks(ocx + 3, ocy)
            send_chunks(ocx + 3, ocy + 1)
            send_chunks(ocx + 3, ocy + 2)
            send_chunks(ocx + 3, ocy + 3)
        elseif iter_slow_2 == 1 then
            send_chunks(ocx + 2, ocy + 3)
            send_chunks(ocx + 1, ocy + 3)
            send_chunks(ocx, ocy + 3)
            send_chunks(ocx - 1, ocy + 3)
        elseif iter_slow_2 == 2 then
            send_chunks(ocx - 2, ocy + 3)
            send_chunks(ocx - 3, ocy + 3)
            send_chunks(ocx - 3, ocy + 2)
            send_chunks(ocx - 3, ocy + 1)
        elseif iter_slow_2 == 3 then
            send_chunks(ocx - 3, ocy)
            send_chunks(ocx - 3, ocy - 1)
            send_chunks(ocx - 3, ocy - 2)
            send_chunks(ocx - 3, ocy - 3)
        elseif iter_slow_2 == 4 then
            send_chunks(ocx - 2, ocy - 3)
            send_chunks(ocx - 1, ocy - 3)
            send_chunks(ocx, ocy - 3)
            send_chunks(ocx + 1, ocy - 3)
        else
            send_chunks(ocx + 2, ocy - 3)
            send_chunks(ocx + 3, ocy - 3)
            send_chunks(ocx + 3, ocy - 2)
            send_chunks(ocx + 3, ocy - 1)
        end
        net.proxy_bin_send(KEY_WORLD_END, string.char(math.min(priority + 2, 16)) .. pos_data)
        iter_slow_2 = iter_slow_2 + 1
        if iter_slow_2 == 6 then
            iter_slow_2 = 0
        end
    end
end

-- Position is local bridge metadata. Persist it on every End so even
-- unchanged terrain can be assigned and released from the first frame.
local last_x,last_y,last_cx,last_cy,last_form,last_world,location
local function metadata(x,y,cx,cy,form,run)
    if x~=last_x or y~=last_y or cx~=last_cx or cy~=last_cy or form~=last_form or run~=last_world then
        location=x..":"..y..":"..cx..":"..cy..":"..form..":"..run
        last_x,last_y,last_cx,last_cy,last_form,last_world=x,y,cx,cy,form,run
    end
    return location
end

-- Only the local proxy can request a current observation. Do not copy
-- network bytes into an area or honour arbitrary remote coordinates.
local requests={}
net.net_handling.proxy[3]=function(_,data)
    if ctx.biome_pending then return end
    if type(data)~="string" or #data>32 or #requests>=8 then return end
    local x,y,run=data:match("^(%-?%d+):(%-?%d+):(%d+)$")
    x,y,run=tonumber(x),tonumber(y),tonumber(run)
    if not x or not y or not run or run~=tonumber(ctx.proxy_opt.world_num) then return end
    for _,v in ipairs(requests) do
        if v[1]==x and v[2]==y and v[3]==run then return end
    end
    requests[#requests+1]={x,y,run}
end
-- After a portal or a long teleport, the adaptive scan may still need
-- 96 frames to revisit an adjacent area. Give the 8 neighbours one local
-- pass while the link has recovered. Share the existing sample budget,
-- keep owner/check hints ahead, and cancel if the player leaves again.
local center_x,center_y,next_extra
local jump
local directions={{-1,0},{1,0},{0,1},{0,-1},{-1,1},{1,1},{-1,-1},{1,-1}}
local function early_sample(x,y,frame,pos_data,priority)
    if center_x and (center_x~=x or center_y~=y) then
        if priority==0 and int>8 and math.max(math.abs(x-center_x),math.abs(y-center_y))>3 then
            jump={x=x,y=y,run=ctx.proxy_opt.world_num,index=1,last=frame+48}
        else
            jump=nil
        end
    end
    if not center_x or frame%int==0 then center_x,center_y=x,y end
    if next_extra and frame<next_extra then return end
    if center_x~=x or center_y~=y then
        center_x,center_y=x,y
        if send_chunks(x,y) then
            net.proxy_bin_send(KEY_WORLD_END,string.char(0)..pos_data)
            next_extra=frame+4
        end
        return
    end
    while #requests>0 do
        local req=table.remove(requests,1)
        local distance=math.max(math.abs(req[1]-x),math.abs(req[2]-y))
        if req[3]==tonumber(ctx.proxy_opt.world_num) and distance<=3
            and (priority==0 or distance<=2) and (distance~=0 or frame%int~=0) then
            if send_chunks(req[1],req[2]) then
                local pri=distance==0 and 0 or math.min(priority+math.min(distance,2),16)
                net.proxy_bin_send(KEY_WORLD_END,string.char(pri)..pos_data)
                next_extra=frame+4
            end
            return
        end
    end
    if not jump then return end
    if jump.x~=x or jump.y~=y or jump.run~=ctx.proxy_opt.world_num
        or frame>jump.last or priority~=0 or int<=8 then
        jump=nil
        return
    end
    if (tonumber(ctx.proxy_opt.foxy_net_pressure) or 0)>=2 or ctx.proxy_opt.foxy_recovering then return end
    local dir=directions[jump.index]
    jump.index=jump.index+1
    if jump.index>#directions then jump=nil end
    if send_chunks(x+dir[1],y+dir[2]) then
        net.proxy_bin_send(KEY_WORLD_END,string.char(1)..pos_data)
        next_extra=frame+4
    end
end
local wait

function world_sync.on_biome_ready()
    requests = {}
    jump, center_x, center_y, next_extra, wait = nil, nil, nil, nil, nil
    last_world = nil
end

function world_sync.on_world_update()
    if ctx.run_ended or (wait ~= nil and wait > GameGetFrameNum()) then
        return
    end
    wait = nil
    local auto=ModSettingGet("quant.ew.adaptive_world_sync")
    int=sync_interval(ModSettingGet("quant.ew.world_sync"),ctx.proxy_opt.foxy_net_pressure,GameGetFrameNum(),auto~=false)
    local cx, cy = GameGetCameraPos()
    cx, cy = math.floor(cx / CHUNK_SIZE), math.floor(cy / CHUNK_SIZE)
    local player_data = ctx.my_player
    if not EntityGetIsAlive(player_data.entity) then
        return
    end
    local px, py = EntityGetTransform(player_data.entity)
    -- Original Chunk x/y
    local ocx, ocy = math.floor(px / CHUNK_SIZE), math.floor(py / CHUNK_SIZE)
    local n = 0
    if EntityHasTag(ctx.my_player.entity, "ew_notplayer") or GameHasFlagRun("ending_game_completed") then
        n = 1
    end
    local pos_data=metadata(ocx,ocy,cx,cy,n,ctx.proxy_opt.world_num)
    if math.abs(cx - ocx) > 2 or math.abs(cy - ocy) > 2 then
        if ctx.spectating_over_peer_id ~= nil and ctx.spectating_over_peer_id ~= ctx.my_id then
            if GameGetFrameNum() % 3 ~= 2 then
                get_all_chunks(cx, cy, pos_data, 16, false)
            else
                get_all_chunks(ocx, ocy, pos_data, 16, true)
            end
        else
            wait = GameGetFrameNum() + 30
        end
    else
        local pri = 0
        if EntityHasTag(ctx.my_player.entity, "ew_notplayer") then
            pri = 16
        end
        get_all_chunks(ocx, ocy, pos_data, pri, true)
        early_sample(ocx,ocy,GameGetFrameNum(),pos_data,pri)
    end
end

local PixelRun_const_ptr = ffi.typeof("struct PixelRun const*")

function world_sync.handle_world_data(datum)
    if rust_decode_ready then
        -- `datum` is a Lua string and stays alive across this call, so passing
        -- its address is safe.
        local ptr = tonumber(ffi.cast("intptr_t", ffi.cast("const char*", datum)))
        local ok, res = pcall(ewext.decode_area, ptr, #datum)
        if ok then
            last_decoded_pixels = res or 0
            return
        end
        -- Drop this packet rather than retrying it in Lua. decode_area's error
        -- is usually its header/run-count validation rejecting the blob, and
        -- world.decode does no such validation - handing it a buffer the
        -- validator refused is how a bad packet gets to walk off the end of it.
        rust_decode_failures = rust_decode_failures + 1
        print(
            "Native world decode failed ("
                .. rust_decode_failures
                .. "/"
                .. RUST_DECODE_MAX_FAILURES
                .. "), dropping packet: "
                .. tostring(res)
        )
        if rust_decode_failures >= RUST_DECODE_MAX_FAILURES then
            rust_decode_ready = false
            print("Native world decode failed too often, reverting to Lua for the rest of the session")
        end
        return
    end
    local grid_world = world_ffi.get_grid_world()
    local header = ffi.cast("struct EncodedAreaHeader const*", ffi.cast("char const*", datum))
    local runs = ffi.cast(PixelRun_const_ptr, ffi.cast("const char*", datum) + ffi.sizeof(world.EncodedAreaHeader))
    world.decode(grid_world, header, runs)
end

-- Pixels the last native decode actually wrote, and how many blobs it has
-- rejected so far. Exposed for debugging rather than logged: a chunk arrives
-- many times a second, so printing per decode would be unreadable and would
-- itself cost more than the decode.
function world_sync.native_decode_stats()
    return last_decoded_pixels, rust_decode_failures, rust_decode_ready
end

net.net_handling.proxy[0] = function(_, value)
    if not ctx.biome_pending then world_sync.handle_world_data(value) end
end

return world_sync
