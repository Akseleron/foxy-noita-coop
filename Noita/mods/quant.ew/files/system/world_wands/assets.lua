-- Only audited vanilla loose wand asset paths, never a path from a dropped
-- inventory entity or an arbitrary file supplied by a network peer.
return function(path)
    local root = "data/entities/items/"
    if type(path) ~= "string" or #path > 96 or path:sub(1, #root) ~= root then
        return false
    end
    local name = path:sub(#root + 1)
    return name:match("^wand_level_%d%d[%w_]*%.xml$") ~= nil
        or name:match("^wand_unshuffle_%d%d[%w_]*%.xml$") ~= nil
        or name:match("^wands/level_%d%d/wand_%d+%.xml$") ~= nil
end
