-- Foxy Noita Co-op. Extend the relation matrix in one pass. Each existing
-- faction keeps its original row and column order, including other mods.
local path = "data/genome_relations.csv"
local rows, ghost, duel = {}, {"notplayer"}, {"player_pvp"}
for record in ModTextFileGetContent(path):gmatch("[^\r\n]+") do
    if #rows == 0 then
        rows[1] = record .. ",notplayer,player_pvp"
    else
        local player = record:match("^player,")
        local a = player and "-1000" or "1000"
        local b = player and "-1000" or "0"
        ghost[#ghost + 1] = a
        duel[#duel + 1] = b
        rows[#rows + 1] = record .. "," .. a .. "," .. b
    end
end

-- Preserve the effective relations of the original two sequential additions.
-- Other ghosts are friendly. A ghost and a PvP actor are mutually neutral.
rows[#rows + 1] = table.concat(ghost, ",") .. ",1000,0"
rows[#rows + 1] = table.concat(duel, ",") .. ",0,0"
ModTextFileSetContent(path, table.concat(rows, "\r\n"))
return {}
