local rpc = net.new_rpc_namespace()
local letters = dofile_once("mods/quant.ew/files/system/nickname_font.lua")
local nickname = {}

local white = "data/fonts/font_pixel_white.xml"
local runes = "mods/quant.ew/files/resource/font_pixel_runes.xml"
local fonts = {
    [white] = letters.prepare(white, "mods/quant.ew/files/resource/ew_label_white_"),
    [runes] = letters.prepare(runes, "mods/quant.ew/files/resource/ew_label_runes_"),
}

function nickname.clear(entity)
    for _, component in ipairs(EntityGetComponentIncludingDisabled(entity, "SpriteComponent", "ew_nickname") or {}) do
        EntityRemoveComponent(entity, component)
    end
end

function nickname.add_label(player_entity, text, font_filename, scale, alpha, ox, oy)
    if not player_entity or player_entity == 0 or not EntityGetIsAlive(player_entity) then return end
    nickname.clear(player_entity)
    if EntityHasTag(player_entity, "polymorphed_cessation")
        or EntityHasTag(player_entity, "polymorphed_player")
        or ModSettingGet("quant.ew.disable_nametags")
    then
        return
    end

    scale = scale or 1
    local layers, width = letters.layout(fonts[font_filename] or fonts[white], letters.clean(text))
    local first
    for _, layer in ipairs(layers) do
        local component = EntityAddComponent2(player_entity, "SpriteComponent", {
            _tags = "ew_nickname",
            image_file = layer.path,
            is_text_sprite = true,
            offset_x = ox or width * 0.5,
            offset_y = oy or 13 + 12 / scale,
            update_transform = true,
            update_transform_rotation = false,
            fog_of_war_hole = true,
            text = layer.text,
            z_index = 1,
            alpha = alpha or 0.5,
            emissive = true,
            has_special_scale = true,
            special_scale_x = scale,
            special_scale_y = scale,
        })
        first = first or component
    end
    return first
end

local function local_name()
    local name = letters.clean(ctx.proxy_opt.name)
    if name ~= "" then return name end
end

function nickname.on_local_player_spawn(my_player)
    my_player.name = local_name() or my_player.name
end

local function redraw(player)
    if player.dc or not player.entity or not EntityGetIsAlive(player.entity) then return end
    local dead = EntityHasTag(player.entity, "ew_notplayer")
    nickname.add_label(player.entity, player.name, dead and runes or white, 0.75, dead and 0.75 or nil)
end

-- Steam may fill the owner's persona after the game bridge is already up.
function nickname.on_local_name_changed()
    local name = local_name()
    local player = ctx.my_player
    if player and name and player.name ~= name then
        player.name = name
        if player.entity and EntityGetIsAlive(player.entity)
            and EntityGetFirstComponentIncludingDisabled(player.entity, "SpriteComponent", "ew_nickname") then
            redraw(player)
        end
        if ctx.ready and not ctx.run_ended then rpc.send_name(name) end
    end
end

-- A cached label is a hint for the first frame only. A delayed hint must
-- never revert an RPC name or overwrite a known alias after reconnect.
function nickname.on_peer_label(peer_id, player, value)
    if player.name ~= "[Peer " .. peer_id .. "]" then return end
    local name = letters.clean(value)
    if name == "" then return end
    player.name = name
    redraw(player)
end

function nickname.on_client_spawned(peer_id, player_data)
    local pending = ctx.pending_labels
    local hint = pending and pending[peer_id]
    if pending then pending[peer_id] = nil end
    if player_data.name == "[Peer " .. peer_id .. "]" then
        local name = letters.clean(hint)
        if name ~= "" then player_data.name = name end
        -- Always ask the owner, even if a cached name was available.
        net.rpc_intro(peer_id, rpc.send_name, local_name(), true)
    end
    redraw(player_data)
end

function nickname.on_should_send_updates(peer)
    local name = local_name()
    if not name then return end
    if peer == nil then
        rpc.send_name(name)
    else
        net.rpc_intro(peer, rpc.send_name, name)
    end
end

rpc.opts_intro()
rpc.opts_reliable()
function rpc.send_name(value, pong)
    local player = ctx.rpc_player_data
    local name = letters.clean(value)
    if player and name ~= "" and player.name ~= name then
        player.name = name
        redraw(player)
    end
    if pong == true and ctx.rpc_peer_id then nickname.on_should_send_updates(ctx.rpc_peer_id) end
end

return nickname
