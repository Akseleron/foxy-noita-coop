-- Noita's text SpriteComponent does not reliably decode multibyte names.
-- Use the installed font's own glyphs at ASCII indices. A mixed name costs
-- at most three sprites, built at spawn/name change, with no GUI frame hook.
local M = {}
local max_chars, max_width = 32, 180

-- LuaJIT in Noita has no utf8 library. Reject truncated, overlong, surrogate
-- and out-of-range sequences and never inspect more than 128 input bytes.
local function glyphs(value)
    local s = type(value) == "string" and value:sub(1, 128) or ""
    local pos = 1
    return function()
        while pos <= #s do
            local start, a = pos, s:byte(pos)
            pos = pos + 1
            if a < 128 then return a, s:sub(start, start) end
            if a >= 194 and a <= 244 then
                local n = a < 224 and 1 or a < 240 and 2 or 3
                local id = a % (2 ^ (6 - n))
                for _ = 1, n do
                    local b = s:byte(pos)
                    if not b or b < 128 or b >= 192 then break end
                    id, pos = id * 64 + b - 128, pos + 1
                end
                if pos == start + n + 1 and (n < 2 or id >= 2048) and (n < 3 or id >= 65536)
                    and (id < 55296 or id > 57343) and id <= 1114111 then
                    return id, s:sub(start, pos - 1)
                end
            end
        end
    end
end

function M.clean(value)
    local result = {}
    for id, char in glyphs(value) do
        if id >= 32 and (id < 127 or id >= 160) and not (id >= 0x200B and id <= 0x200F)
            and not (id >= 0x2028 and id <= 0x202E) and not (id >= 0x2060 and id <= 0x206F)
            and id ~= 0xFEFF then
            -- Do not let a nickname be interpreted as a translation key.
            result[#result + 1] = id == 36 and "_" or id == 160 and " " or char
            if #result == max_chars then break end
        end
    end
    return table.concat(result):match("^%s*(.-)%s*$")
end

local function alias(tag, index, width)
    local t = tag:gsub(' id="%d+"', ' id="' .. index .. '"', 1)
    if width then t = t:gsub(' width="%d+"', ' width="' .. width .. '"', 1) end
    return t .. "</QuadChar>"
end

function M.prepare(source, prefix)
    local text = ModTextFileGetContent(source) or ""
    local first = text:find("<QuadChar", 1, true)
    local font = { source = source, space = tonumber(text:match("<WordSpace>%s*(%d+)")) or 6,
        widths = {}, masks = {}, paths = {}, encoded = {} }
    local tags, ids = {}, {}
    for tag in text:gmatch("<QuadChar%s+[^>]+>") do
        local id = tonumber(tag:match(' id="(%d+)"'))
        local w = tonumber(tag:match(' width="(%d+)"'))
        if id and w and w >= 1 and w <= 10 and not tags[id] then
            tags[id], font.widths[id] = tag, w
            if id ~= 32 then ids[#ids + 1] = id end
        end
    end
    if not first or not tags[32] then return font end
    -- Group the common Latin and Cyrillic alphabets so a single script
    -- usually needs just one page. No peer-controlled bytes enter the XML.
    local function priority(id)
        if id == 1025 or id == 1105 or (id >= 1040 and id <= 1103) then return 1 end
        if id >= 48 and id <= 122 then return 2 end
        return 3
    end
    table.sort(ids, function(a, b)
        if priority(a) == priority(b) then return a < b end
        return priority(a) < priority(b)
    end)
    local head = text:sub(1, first - 1) .. alias(tags[32], 32)
    -- Reserve printable codes 37..46 for invisible advances of widths 1..10.
    for width = 1, 10 do
        font.masks[width] = string.char(36 + width)
        head = head .. alias(tags[32], 36 + width, width)
    end
    -- 83 slots per page, skipping '$' so labels remain literal.
    for page = 1, math.min(3, math.ceil(#ids / 83)) do
        local out = { head }
        for slot = 1, 83 do
            local id = ids[(page - 1) * 83 + slot]
            if not id then break end
            local byte = slot <= 3 and 32 + slot or 43 + slot
            font.encoded[id] = { page, string.char(byte) }
            out[#out + 1] = alias(tags[id], byte)
        end
        local path = prefix .. page .. ".xml"
        ModTextFileSetContent(path, table.concat(out, "\n") .. "\n</FontData>")
        font.paths[page] = path
    end
    return font
end

function M.layout(font, name)
    local chars, width, plain, uses, missing, visible = {}, 0, true, {}, nil, false
    for id, char in glyphs(name) do
        local w = id == 32 and font.space or font.widths[id]
        local ref = font.encoded[id]
        if id == 32 or ref or (id >= 33 and id <= 126) then
            w = w or 6
            if width + w > max_width or #chars == max_chars then break end
            width = width + w
            chars[#chars + 1] = { char, ref, w }
            if ref then uses[ref[1]] = true end
            if id > 126 then plain = false end
            if id ~= 32 then visible = true end
        elseif not missing then
            missing = id
        end
    end
    -- Unknown decorative symbols do not displace supported letters.
    -- Keep all-symbol names distinguishable even with a limited game font.
    if not visible then return M.layout(font, missing and ("U+%04X"):format(missing) or "Player") end
    local layers = {}
    if plain then
        local text = {}
        for i, item in ipairs(chars) do text[i] = item[1] end
        layers[1] = { path = font.source, text = table.concat(text) }
    else
        for page, path in ipairs(font.paths) do
            if uses[page] then
                local text = {}
                for i, item in ipairs(chars) do
                    local ref = item[2]
                    text[i] = ref and ref[1] == page and ref[2] or font.masks[item[3]] or " "
                end
                layers[#layers + 1] = { path = path, text = table.concat(text) }
            end
        end
    end
    return layers, width
end

return M
