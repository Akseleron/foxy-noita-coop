function throw_item()
    local ent=GetUpdatedEntityID()
    -- Personal stock stays outside DES while the pickup is in flight. Its
    -- own transaction releases it only once the real throw is on the map.
    local ok,handled=pcall(CrossCall,"ew_foxy_stock_throw",ent)
    if ok and handled then return end
    CrossCall("ew_thrown",ent)
end
