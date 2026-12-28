local function early_init()
    if #ModLuaFileGetAppends("mods/quant.ew/files/core/early_init.lua") == 0 then
        -- Use appends to store data
        ModLuaFileAppend("mods/quant.ew/files/core/early_init.lua", "mods/quant.ew/files/core/early_init_marker.lua")

        -- Early init stuff, called before main "mod" is loaded. Meaning we can append to data/scripts/init.lua
        dofile("mods/quant.ew/files/core/early_init.lua")
    end
end

dofile("data/scripts/lib/mod_settings.lua") -- see this file for documentation on some of the features.

-- This file can't access other files from this or other mods in all circumstances.
-- Settings will be automatically saved.
-- Settings don't have access unsafe lua APIs.

-- Use ModSettingGet() in the game to query settings.
-- For some settings (for example those that affect world generation) you might want to retain the current value until a certain point, even
-- if the player has changed the setting while playing.
-- To make it easy to define settings like that, each setting has a "scope" (e.g. MOD_SETTING_SCOPE_NEW_GAME) that will define when the changes
-- will actually become visible via ModSettingGet(). In the case of MOD_SETTING_SCOPE_NEW_GAME the value at the start of the run will be visible
-- until the player starts a new game.
-- ModSettingSetNextValue() will set the buffered value, that will later become visible via ModSettingGet(), unless the setting scope is MOD_SETTING_SCOPE_RUNTIME.

function mod_setting_change_callback(mod_id, gui, in_main_menu, setting, old_value, new_value)
    print(tostring(new_value))
end

local mod_id = "quant.ew" -- This should match the name of your mod's folder.
local prfx = mod_id .. "."
mod_settings_version = 1 -- This is a magic global that can be used to migrate settings to new mod versions. call mod_settings_get_version() before mod_settings_update() to get the old value.
mod_settings = {}

--KEY SWITCHER IS FROM NOITA FAIR MOD <3 thx
--- gather keycodes from game file
local function gather_key_codes()
    local arr = {}
    arr["0"] = GameTextGetTranslatedOrNot("$menuoptions_configurecontrols_action_unbound")
    local keycodes_all = ModTextFileGetContent("data/scripts/debug/keycodes.lua")
    for line in keycodes_all:gmatch("Key_.-\n") do
        local _, key, code = line:match("(Key_)(.+) = (%d+)")
        arr[code] = key:upper()
    end
    return arr
end
local keycodes = gather_key_codes()

local function pending_input()
    for code, _ in pairs(keycodes) do
        if InputIsKeyJustDown(code) then
            return code
        end
    end
end

local function ui_get_input(_, gui, _, im_id, setting)
    local setting_id = prfx .. setting.id
    local current = tostring(ModSettingGetNextValue(setting_id)) or "0"
    local current_key = "[" .. keycodes[current] .. "]"

    if setting.is_waiting_for_input then
        current_key = GameTextGetTranslatedOrNot("$menuoptions_configurecontrols_pressakey")
        local new_key = pending_input()
        if new_key then
            ModSettingSetNextValue(setting_id, new_key, false)
            setting.is_waiting_for_input = false
        end
    end

    GuiLayoutBeginHorizontal(gui, 0, 0, true, 0, 0)
    GuiText(gui, mod_setting_group_x_offset, 0, setting.ui_name)
    GuiTooltip(gui, setting.ui_description, GameTextGetTranslatedOrNot("$menuoptions_reset_keyboard"))

    GuiText(gui, 8, 0, "")
    local _, _, _, x, y = GuiGetPreviousWidgetInfo(gui)
    local w, h = GuiGetTextDimensions(gui, current_key)
    GuiOptionsAddForNextWidget(gui, GUI_OPTION.ForceFocusable)
    GuiImageNinePiece(gui, im_id, x, y, w, h, 0)
    local _, _, hovered = GuiGetPreviousWidgetInfo(gui)
    if hovered then
        GuiTooltip(gui, setting.ui_description, GameTextGetTranslatedOrNot("$menuoptions_reset_keyboard"))
        GuiColorSetForNextWidget(gui, 1, 1, 0.7, 1)
        if InputIsMouseButtonJustDown(1) then
            setting.is_waiting_for_input = true
        end
        if InputIsMouseButtonJustDown(2) or InputIsMouseButtonJustDown(3) then
            GamePlaySound("ui", "ui/button_click", 0, 0)
            ModSettingSetNextValue(setting_id, setting.value_default, false)
            setting.is_waiting_for_input = false
        end
    end
    if keycodes[current] == "BACKSPACE" then
        current_key = GameTextGetTranslatedOrNot("$current_language") == "русский"
            and "[СРЕДНЯЯ КНОПКА МЫШИ]" or "[MIDDLE MOUSE BUTTON]"
    end
    GuiText(gui, 0, 0, current_key)

    GuiLayoutEnd(gui)
end

local russian_settings = {
    keybinds = {"Клавиши", "Управление метками, голосовым чатом и наблюдением."},
    rebind_ping = {"Поставить метку", "Отмечает точку для остальных игроков."},
    rebind_lspectate = {"Предыдущий игрок", "Переключает камеру наблюдения на предыдущего игрока."},
    rebind_rspectate = {"Следующий игрок", "Переключает камеру наблюдения на следующего игрока."},
    rebind_sspectate = {"Камера на себя", "Возвращает камеру к своему персонажу."},
    rebind_mspectate = {"Ближайший игрок", "Переключает наблюдение на ближайшего игрока."},
    rebind_ptt = {"Клавиша голосового чата", "Клавиша для режима «Нажать, чтобы говорить». Сам режим включается в прокси."},
    ptt_toggle = {"Голос по нажатию вместо удержания", "Одно нажатие включает микрофон, следующее выключает его."},
    text = {"Открыть текстовый чат", "Открывает поле ввода сообщения."},
    stoptext = {"Закрыть текстовый чат", "Убирает поле ввода, чтобы вернуться к управлению."},
    no_gamepad = {"Не добавлять кнопки геймпада", "Не назначает дополнительные кнопки контроллера для действий этого мода."},
    ui = {"Интерфейс", "Настройки чата, меток и отображения других игроков."},
    notext = {"Скрыть текстовый чат", "Не показывает текстовые сообщения на экране."},
    nochathint = {"Скрыть подсказку чата", "Убирает надпись с клавишей открытия чата."},
    textcolor = {"Осветление имён в чате", "0 — основной цвет игрока; 255 — белый."},
    textaltcolor = {"Осветление сообщений", "0 — дополнительный цвет игрока; 255 — белый."},
    ping_life = {"Время жизни метки", "Сколько секунд метка остаётся на экране."},
    ping_size = {"Дополнительный размер метки", "На сколько пикселей увеличить отображение метки."},
    disable_cursors = {"Скрыть курсоры игроков", "Не показывает, куда наведены курсоры других игроков."},
    disable_arrows = {"Скрыть стрелки игроков", "Убирает указатели направления на других игроков."},
    disable_nametags = {"Скрыть имена игроков", "Убирает подписи над другими персонажами."},
    misc = {"Сеть и прочее", "Синхронизация мира, возрождение, команды и журналы диагностики."},
    personal_shops = {"Личные магазины и палочки", "Только хост, с нового забега. Каждый покупает свою копию товара в магазинах и подбирает свои палочки, сгенерированные картой. Выброшенные игроками вещи остаются общими."},
    revive_on_drop = {"Возрождение при броске сердца", "В подходящем режиме бросок или сброс сердца-статуи возрождает игрока на месте."},
    flex = {"Гибкое обновление участков мира", "Экспериментальный режим обновления участков мира. Может помочь с нагрузкой, но бывает нестабильным."},
    log_performance = {"Записывать данные о нагрузке", "Добавляет замеры производительности в журнал игры."},
    native_world_decode = {"Быстрая обработка мира", "Обрабатывает полученный ландшафт через ewext. При проблемах с ландшафтом можно выключить и перезапустить игру, чтобы вернуться к Lua."},
    cache = {"Отключить кеш сущностей", "Каждый кадр заново читает данные объектов. Медленнее; нужно только для диагностики рассинхрона."},
    enable_log = {"Вести журнал Noita", "Сохраняет сообщения мода для диагностики. Может слегка влиять на производительность."},
    text_range = {"Дальность текстового чата", "Расстояние для местного чата в пикселях. 0 отключает ограничение по расстоянию."},
    tetherrange = {"Радиус привязки игроков", "Расстояние в пикселях, в пределах которого режим привязки удерживает игроков. 0 отключает привязку."},
    entity_sync = {"Интервал синхронизации объектов", "Отправляет изменения объектов под вашим управлением раз в указанное число кадров."},
    world_sync = {"Интервал синхронизации мира", "Частота синхронизации изменений ландшафта. Меньшее значение обновляет чаще."},
    projectile_cost = {"Ускорить расчёт полёта", "Сокращает повторные вызовы для горизонтальной дуги, орбиты и спирали. Работает только с проверенными скриптами игры. Изменение вступит в силу после перезапуска."},
    burst_effects = {"Лёгкие эффекты залпов", "При массовой стрельбе ниже 50 FPS уменьшает яркость части вспышек и частоту декоративных искр у роющих молний, плевков и дроби. Действует на этом компьютере для новых снарядов."},
    adaptive_world_sync = {"Адаптация под слабый интернет", "При сетевой перегрузке автоматически реже передаёт изменения ландшафта. Движение и события не замедляет."},
    rocks = {"Лимит особых объектов", "Максимум особых снарядов и предметов для синхронизации. −1 снимает лимит."},
    disable_shield = {"Отключить щит после смерти", "Не выдавать ваш щит носителю сердца или игроку, за которым вы наблюдаете. Щиты других участников сохраняются."},
    team = {"Команда для дружеского огня", "0 — без команды. −1 — дружественный режим. Другие числа задают номер команды."},
}

local function localize_settings(entries, is_russian)
    if not is_russian then return end
    for _, setting in ipairs(entries) do
        local translation = russian_settings[setting.id or setting.category_id]
        if translation then
            setting.ui_name = translation[1]
            setting.ui_description = translation[2]
        end
        if setting.settings then localize_settings(setting.settings, is_russian) end
    end
end

local function build_settings()
    local settings = {
        {
            category_id = "keybinds",
            ui_name = "keybinds",
            ui_description = "keybinds",
            settings = {
                {
                    id = "rebind_ping",
                    ui_name = "Ping button",
                    ui_description = "ping",
                    value_default = "42",
                    ui_fn = ui_get_input,
                    is_waiting_for_input = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "rebind_lspectate",
                    ui_name = "spectate left Button",
                    ui_description = "left",
                    value_default = "54",
                    ui_fn = ui_get_input,
                    is_waiting_for_input = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "rebind_rspectate",
                    ui_name = "spectate right Button",
                    ui_description = "right",
                    value_default = "55",
                    ui_fn = ui_get_input,
                    is_waiting_for_input = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "rebind_sspectate",
                    ui_name = "spectate self Button",
                    ui_description = "self",
                    value_default = "56",
                    ui_fn = ui_get_input,
                    is_waiting_for_input = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "rebind_mspectate",
                    ui_name = "spectate near Button",
                    ui_description = "near",
                    value_default = "52",
                    ui_fn = ui_get_input,
                    is_waiting_for_input = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "rebind_ptt",
                    ui_name = "push to talk",
                    ui_description = "push to talk, options in proxy VoIP",
                    value_default = "23",
                    ui_fn = ui_get_input,
                    is_waiting_for_input = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "ptt_toggle",
                    ui_name = "toggle mute",
                    ui_description = "toggle mute instead of hold to push to talk",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "text",
                    ui_name = "text",
                    ui_description = "hi",
                    value_default = "40",
                    ui_fn = ui_get_input,
                    is_waiting_for_input = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "stoptext",
                    ui_name = "stop text",
                    ui_description = "bye",
                    value_default = "76",
                    ui_fn = ui_get_input,
                    is_waiting_for_input = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "no_gamepad",
                    ui_name = "dont add keybinds for gamepad",
                    ui_description = ":(",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
            },
        },
        {
            category_id = "ui",
            ui_name = "ui",
            ui_description = "ui",
            settings = {
                {
                    id = "notext",
                    ui_name = "no text",
                    ui_description = ":c",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "nochathint",
                    ui_name = "no chat hint",
                    ui_description = ":c",
                    value_default = true,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "textcolor",
                    ui_name = "chat nickname brightening",
                    ui_description = "0 - player primary color, 255 - white, default - 63",
                    value_default = 0,
                    value_min = 0,
                    value_max = 255,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "textaltcolor",
                    ui_name = "chat message brightening",
                    ui_description = "0 - player secondary color, 255 - white, default - 191",
                    value_default = 255,
                    value_min = 0,
                    value_max = 255,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "ping_life",
                    ui_name = "ping lifetime",
                    ui_description = "in seconds",
                    value_default = "6.0",
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "ping_size",
                    ui_name = "ping extra size",
                    ui_description = "in pixels",
                    value_default = "0.0",
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "disable_cursors",
                    ui_name = "disable others cursors",
                    ui_description = "bool",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "disable_arrows",
                    ui_name = "disable others arrows",
                    ui_description = "bool",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "disable_nametags",
                    ui_name = "disable others name tags",
                    ui_description = "bool",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
            },
        },
        {
            category_id = "misc",
            ui_name = "misc",
            ui_description = "misc",
            settings = {
                {
                    id = "personal_shops",
                    ui_name = "Personal shops and world wands",
                    ui_description = "Host only; applied on a new run. Each player gets personal shop stock and ordinary map-spawned wands. Items dropped by players are shared.",
                    value_default = true,
                    scope = MOD_SETTING_SCOPE_NEW_GAME,
                },
                {
                    id = "revive_on_drop",
                    ui_name = "revive heart statue on drop",
                    ui_description = "respawn dead player anywhere when their heart statue is dropped or thrown",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "flex",
                    ui_name = "flexible updates",
                    ui_description = "some esotaric chunk thing, may help performance, buggy",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "log_performance",
                    ui_name = "log performance data",
                    ui_description = "logs performance data to your log",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "native_world_decode",
                    ui_name = "native world decode",
                    ui_description = "decode incoming terrain in ewext instead of lua, which is several times faster. turn off to fall back to the lua decoder if incoming terrain looks wrong. takes effect on the next game start",
                    value_default = true,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "cache",
                    ui_name = "bypass entity cache",
                    ui_description = "re-read entity data from the game every frame instead of caching it. slower; only for debugging desyncs",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "enable_log",
                    ui_name = "enable log",
                    ui_description = "enabled noita log costing some performance",
                    value_default = true,
                    scope = MOD_SETTING_SCOPE_NEW_GAME,
                },
                {
                    id = "text_range",
                    ui_name = "text chat range",
                    ui_description = "range in pixels for text chat, 0 for disabled",
                    value_default = "0",
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "tetherrange",
                    ui_name = "tether range",
                    ui_description = "radius in pixels, 0 for disabled",
                    value_default = "0",
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                --[[{
                    id = "entity_sync",
                    ui_name = "entity sync interval",
                    ui_description = "every N frames entitys under your authority are synced",
                    value_default = "2",
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },]]
                {
                    id = "world_sync",
                    ui_name = "world sync interval",
                    ui_description = "rate at which world is synced~",
                    value_default = "4",
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "projectile_cost",
                    ui_name = "Faster projectile updates",
                    ui_description = "Skip redundant calls for horizontal, orbit and spiral modifiers in recognized game scripts. Requires a restart.",
                    value_default = true,
                    scope = MOD_SETTING_SCOPE_RESTART,
                },
                {
                    id = "burst_effects",
                    ui_name = "Lighter effects in dense volleys",
                    ui_description = "Below 50 FPS, reduce some glows and cosmetic sparks on new digging bolts, spitter bolts and buckshot during dense volleys. Local to this computer.",
                    value_default = true,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "adaptive_world_sync",
                    ui_name = "Adaptive terrain sync (slow connection)",
                    ui_description = "Reduce terrain snapshot frequency during congestion, restore it gradually when the link recovers; does not throttle player inputs or gameplay events.",
                    value_default = true,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                --[[                {
                    id = "rocks",
                    ui_name = "cap of special item entities to be synced",
                    ui_description = "max amount of proj to be synced, -1 for infinite",
                    value_default = "16",
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },TODO]]
                {
                    id = "disable_shield",
                    ui_name = "Disable shield after death",
                    ui_description = "Stop giving your shield to the heart carrier or spectated player. Other shields stay active.",
                    value_default = false,
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
                {
                    id = "team",
                    ui_name = "friendly fire team",
                    ui_description = "team for friendly fire, 0 no team, -1 friendly",
                    value_default = "0",
                    scope = MOD_SETTING_SCOPE_RUNTIME,
                },
            },
        },
    }
    localize_settings(settings, GameTextGetTranslatedOrNot("$current_language") == "русский")
    return settings
end
mod_settings = build_settings()

-- This function is called to ensure the correct setting values are visible to the game via ModSettingGet(). your mod's settings don't work if you don't have a function like this defined in settings.lua.
-- This function is called:
--        - when entering the mod settings menu (init_scope will be MOD_SETTINGS_SCOPE_ONLY_SET_DEFAULT)
--         - before mod initialization when starting a new game (init_scope will be MOD_SETTING_SCOPE_NEW_GAME)
--        - when entering the game after a restart (init_scope will be MOD_SETTING_SCOPE_RESTART)
--        - at the end of an update when mod settings have been changed via ModSettingsSetNextValue() and the game is unpaused (init_scope will be MOD_SETTINGS_SCOPE_RUNTIME)
function ModSettingsUpdate(init_scope)
    --local old_version = mod_settings_get_version( mod_id ) -- This can be used to migrate some settings between mod versions.
    mod_settings = build_settings()
    mod_settings_update(mod_id, mod_settings, init_scope)
    if ModIsEnabled(mod_id) and (init_scope == 0 or init_scope == 1) then
        print("Running early init fn")
        early_init()
    end
end

-- This function should return the number of visible setting UI elements.
-- Your mod's settings wont be visible in the mod settings menu if this function isn't defined correctly.
-- If your mod changes the displayed settings dynamically, you might need to implement custom logic.
-- The value will be used to determine whether or not to display various UI elements that link to mod settings.
-- At the moment it is fine to simply return 0 or 1 in a custom implementation, but we don't guarantee that will be the case in the future.
-- This function is called every frame when in the settings menu.
function ModSettingsGuiCount()
    return mod_settings_gui_count(mod_id, mod_settings)
end

-- This function is called to display the settings UI for this mod. Your mod's settings wont be visible in the mod settings menu if this function isn't defined correctly.
function ModSettingsGui(gui, in_main_menu)
    mod_settings_gui(mod_id, mod_settings, gui, in_main_menu)
end
