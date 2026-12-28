-- Continue can load an existing EW character while the local proxy is
-- still waiting for the host. This process has no negotiated peer ID,
-- world or systems. Never run the multiplayer spawn path on it.
local guard = dofile_once("mods/quant.ew/files/core/recovery_guard.lua")
local M = {}
local body, gui, remind, spawned
local ru = GameTextGetTranslatedOrNot("$current_language") == "русский"

-- The early file appends run before a bridge can report Ready. Metadata
-- discovery reads persistent flags even in an unattached world. Saved
-- local-health characters also carry the old damage callback.
local local_flag = ew_foxy_has_local_progress or HasFlagPersistent
util.add_cross_call("ew_has_flag", function(key) return local_flag(key) end)
util.add_cross_call("ew_damage_message", function() end)
np.EnableGameSimulatePausing(true)

local function protected_save(e)
    if not e or e == 0 or not EntityGetIsAlive(e) or EntityHasTag(e, "ew_client") then return false end
    if not EntityHasTag(e, "player_unit") then return false end
    -- Do not grant a shield to a fresh solo player or a foreign save.
    if EntityHasTag(e, "ew_peer") and GlobalsGetValue("ew_player_count", "") ~= "" then return true end
    local controls = EntityGetFirstComponentIncludingDisabled(e, "ControlsComponent", "ew_foxy_pickup_paused")
    return controls and controls ~= 0
end

function M.spawn(e)
    spawned = true
    if protected_save(e) then
        body, remind = e, nil
        guard("unattached", body)
    end
end

function M.update()
    local frame = GameGetFrameNum()
    if body then
        guard("unattached", body)
        if not ctx.recovery_guard_active then body = nil end
    end
    if not spawned or body or frame < 60 or (remind and frame < remind) then return end
    GamePrint(ru and "Сначала подключитесь к лобби через прокси EW." or "Join the lobby in the EW proxy first.")
    GamePrint(ru and "Для одиночной игры отключите мод и начните новую игру."
        or "For single player, disable EW and start a new game.")
    remind = frame + 600
end

-- A one-shot message can disappear during the black loading screen.
-- This window never received Ready, so it cannot silently resume later.
function M.draw()
    if not body or not ctx.recovery_guard_active then return end
    gui = gui or GuiCreate()
    GuiStartFrame(gui)
    local w = GuiGetScreenDimensions(gui)
    local function line(y, text, r, g, b)
        GuiColorSetForNextWidget(gui, r, g, b, 1)
        GuiText(gui, math.max(2, (w - GuiGetTextDimensions(gui, text)) / 2), y, text)
    end
    local y = w < 500 and 36 or 9
    local title = ru and "Нет подтверждения от прокси" or "Proxy has not confirmed the session"
    if ctx.recovery_guard_protected then
        title = title .. (ru and " | Защита от урона" or " | Damage shield")
    end
    line(y, title, 1, .82, .36)
    line(y+12, ru and "Esc > Сохранить и выйти" or "Esc > Save and Quit", 1, 1, 1)
    line(y+24, ru and "Дождитесь хоста и запустите Noita из прокси."
        or "Wait for the host, then launch Noita from the proxy.", .82, .91, 1)
end

return M
