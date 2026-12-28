local wire = dofile_once("mods/quant.ew/files/core/wire_fields.lua")
util.prepend(
    "data/scripts/status_effects/effect_curse_radioactive.lua",
    'EntityLoad( "data/entities/misc/convert_radioactive_with_delay.xml", x,y )',
    'CrossCall("ew_greed", x,y)\n' .. 'EntityLoad( "data/entities/misc/convert_radioactive_with_delay.xml", x,y )'
)

local rpc = net.new_rpc_namespace()

rpc.opts_reliable()
function rpc.greed(x, y)
    if not wire.position(x, y) then return end
    EntityLoad("data/entities/misc/convert_radioactive_with_delay.xml", x, y)
end

util.add_cross_call("ew_greed", function(x, y)
    rpc.greed(x, y)
end)

return {}
