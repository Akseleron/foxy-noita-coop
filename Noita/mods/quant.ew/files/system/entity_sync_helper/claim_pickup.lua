-- Runs in the item's VM. Parenting may not have happened yet.
function item_pickup(item, player)
    if EntityHasTag(player, "player_unit") and not EntityHasTag(player, "ew_client") then
        CrossCall("ew_foxy_claim", item, player)
    end
end
