-- DES creates a new local entity for an active boss. Its first vanilla
-- update must build the shield and resistances but must not heal the boss.
-- The orbcount component follows the GID (see ewext/diff_model.rs).
-- Its unused bool distinguishes a previous zero-orb fight from first spawn.
local function apply(source)
    if source:find("local ew_kolmi_restored", 1, true) then return source end
    local changed, counts = source:gsub(
        "(\n%s*)(orbcount%s*=%s*GameGetOrbCountThisRun%s*%(%s*%))",
        [=[%1local ew_kolmi_restored = ComponentGetValue2(orbcount_comp, "value_bool")
        if ew_kolmi_restored then
            orbcount = ComponentGetValue2(orbcount_comp, "value_int") - newgame_n
            GlobalsSetValue("FINAL_BOSS_ACTIVE", "1")
        else
            %2
            ComponentSetValue2(orbcount_comp, "value_bool", true)
        end]=]
    )
    local health
    changed, health = changed:gsub(
        '(ComponentSetValue%s*%(%s*comp%s*,%s*"max_hp"%s*,%s*tostring%s*%(%s*boss_hp%s*%)%s*%)%s*'
            .. 'ComponentSetValue%s*%(%s*comp%s*,%s*"hp"%s*,%s*tostring%s*%(%s*boss_hp%s*%)%s*%))',
        "if not ew_kolmi_restored then\n%1\nend"
    )
    if counts ~= 1 or health ~= 1 or not source:find("local%s+newgame_n%s*=")
        or not source:find("local%s+orbcount_comp%s*=") then
        return nil
    end
    return changed
end
return apply
