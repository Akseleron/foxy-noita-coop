-- Serialized player copies and stale callbacks must never grant immunity.
-- The main Lua state revokes the lease before dispatching network events.
function damage_about_to_be_received(damage, x, y, responsible, critical_hit_chance)
    -- Pre-update N and post-update N+1 bracket the same engine tick.
    -- A new pre-update revokes the previous lease before applying RPCs.
    local lease = GlobalsGetValue("ew_foxy_recovery_damage", "")
    local target = tostring(GetUpdatedEntityID()) .. ":"
    local frame = GameGetFrameNum()
    if damage > 0 and (lease == target .. frame or lease == target .. (frame - 1)) then
        -- Local-health terminal kills can also run from a deferred thread.
        if damage >= 1000000 and responsible == GameGetWorldStateEntity() then
            return damage, critical_hit_chance
        end
        return 0, 0
    end
    return damage, critical_hit_chance
end
