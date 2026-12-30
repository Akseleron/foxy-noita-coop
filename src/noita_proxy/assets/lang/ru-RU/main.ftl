connect_steam = Подключение по Steam
connect_steam_create = Создать лобби
connect_steam_connect = Войти по коду из буфера обмена
connect_steam_workaround_label = Можно вставить код вручную, в том числе в Wayland.
connect_steam_connect_2 = Подключиться по коду
connect_steam_connect_invalid_lobby_id = Код лобби не распознан.

connect_ip = Подключение по IP

lang_picker = Выберите язык

button_confirm = Подтвердить
button_continue = Продолжить
button_retry = Попробовать снова
button_select_again = Выбрать ещё раз
button_back = Назад

button_set_lang = Выбрать язык
button_open_project = Открыть Foxy Noita Co-op на GitHub

modman = Установка мода
modman_found_automatically = Автоматически найденный путь:
modman_use_this = Использовать этот
modman_select_manually = Выбрать вручную
modman_path_to_exe = Выберите путь к noita.exe
modman_invalid_path = Этот путь не подходит
modman_another_path = Выбрать другой путь

player_host = Хост
player_me = Я
player_player = Игрок

noita_not_yet = Ещё не готово. Подождите, прежде чем запускать игру.
noita_can_connect = Ожидается подключение. Можно запускать игру.
noita_connected = Локальный инстанс Ноиты подключен.

netman_save_lobby = Сохранить код лобби в буфер обмена
netman_show_settings = Отобразить экран настроек
netman_apply_settings = Применить настройки для использования в следующем забеге

ip_note = Для прямого входа нужен доступ к UDP-порту хоста. По умолчанию это 5123.
ip_connect = Подключиться по IP
ip_host = Создать сервер

error_occured = Произошла ошибка:
error_missing_version_field = Лобби было создано очень старой версией прокси.
error_version_mismatch = Версии прокси не совпадают. Версия хоста: { $remote_version }. Установленная сейчас версия: { $current_version }.
error_lobby_does_not_exist = Лобби не существует.

launcher_already_started = Noita уже запущена.
launcher_no_command = Не получается запустить Noita: отсутствует команда запуска.
launcher_no_command_2 = Команду запуска можно уточнить с помощью опции --launch-cmd <команда>.
launcher_no_command_3 = Вы можете вставить `noita_proxy --launch-cmd "%command%"` в настройки запуска Steam чтобы перехватить команду, которую Steam использует для запуска.
launcher_start_game = Запустить Noita
launcher_end_run = Закончить забег
launcher_end_run_confirm = Подтвердить
launcher_only_when_awaiting = Запустить игру можно только в состоянии «Ожидается подключение»

connect_settings = Настройки игры
connect_settings_debug = Настройки разработчика
connect_settings_debug_en = Включить читы
connect_settings_debug_fixed_seed = Фиксированный сид мира
connect_settings_seed = Сид:
connect_settings_max_players = Максимум игроков
connect_settings_wsv = Версия синхронизатора мира:
connect_settings_player_tether = Предел расстояния до хоста
connect_settings_player_tether_desc = Телепортирует игроков к хосту, если они слишком далеко.
connect_settings_player_tether_length = Максимальная длина
connect_settings_item_dedup = Синхронизация предметов, созданных при генерации мира.
connect_settings_enemy_hp_scale = Модификатор здоровья противников.
connect_settings_local = Локальные настройки
connect_settings_autostart = Запускать игру автоматически

## Game settings

Player-have-same-starting-loadout = У игроков одинаковые начальные предметы
connect_settings_spacewars = Режим GOG (через Steam)
Health-per-player = Стартовое здоровье
Enable-friendly-fire = Включить дружественный огонь
Have-perk-pools-be-independent-of-each-other = У каждого свой выбор перков в горе
Amount-of-chunks-host-has-loaded-at-once-synced-enemies-and-physics-objects-need-to-be-loaded-in-by-host-to-be-rendered-by-clients = Количество чанков, загруженных хостом за один раз, враги и физические объекты должны быть загружены хостом для передачи другим игрокам
local_health_desc_1 = У каждого игрока свое здоровье, забег заканчивается, когда все игроки умрут.
local_health_desc_2 = Включена механика возрождения.
Health-percent-lost-on-reviving = Процент потери здоровья при возрождении
global_hp_loss = Все игроки теряют здоровье
local_health_alternate_dont_run = Сердце стоит на месте
revive_on_drop = Правила броска сердца возрождения
no_material_damage = Отключить урон от материалов
shared_health_desc_1 = Здоровье общее, но скалируется в зависимости от количества игроков.
shared_health_desc_2 = Процентный урон и полное исцеление скорректированы.
shared_health_desc_3 = Оригинальный игровой режим.
Local-health = Личные ОЗ · призрак сразу
Shared-health = Общее здоровье
Game-mode = Игровой режим
world-sync-is-pixel-sync-note = Примечание: Синхронизация мира относится к части, которая синхронизирует пиксели мира. Враги и другие сущности не затронуты этим.
Higher-values-result-in-less-performance-impact = Чем выше значения, тем меньше влияние на производительность
World-will-be-synced-every-this-many-frames = Мир будет синхронизироваться каждый раз через указанное количество кадров

## Savestate

New-game = Начать новую
Continue = Продолжить игру
savestate_desc = Хотите продолжить игру или начать новую (и сбросить сохранение)?
An-in-progress-run-has-been-detected = Была обнаружена незавершённая игра

## Player appearance

Shift-hue = Смещение тона
Main-color = Основной цвет
Alt-color = Второй цвет
Arm-color = Правая рука
Forearm-color = Левая рука
Cape-color = Плащ
Cape-edge-color = Кромка плаща
Gem = Самоцвет
Amulet = Амулет
Crown = Корона
Reset-colors-to-default = Сбросить цвета

## Connected

Show-debug-info = Показать отладочную информацию
hint_ping = [Средняя кнопка мыши или правый стик] создают метку
hint_spectate = Используйте [',' или левый сегмент d-pad] и ['.' или правый сегмент d-pad] для наблюдения за другими игроками.
Show-debug-plot = Показать отладочный график
Record-everything-sent-to-noita = Записывать всё что отправляется в игру

## IP Connect

ip_could_not_connect = Не удалось подключиться. Проверьте адрес хоста и убедитесь, что у всех одна сборка Foxy Noita Co-op.
ip_wait_for_connection = Подключение к ip...

## Info

Info = Информация
## Local settings

connect_settings_random_ports = Случайный локальный порт

## UX settings

ping-note = Параметры стрелочки-пинга
ping-lifetime = Время жизни стрелки в секундах.
ping-scale = Размер стрелки в юнитах.
ping-lifetime-tooltip = Этот параметр изменяет время жизни стрелочки (секунды*60, т.к. игра должна работать в 60 фпс?). Диапазон: 0-60 секунд.
ping-scale-tooltip = Этот параметр изменяет размер стрелочки. Не знаю какая единица измерения, но диапазон 0-1.5 юнита.

hide-cursors-checkbox = Отключить курсоры других игроков.
hide-cursors-checkbox-tooltip = Иногда можно перепутать курсоры других игроков со своим. Этой галочкой можно отключить их.

## Steam connect

Switch-mode-and-restart = Переключить режим и перезагрузиться
Make-lobby-public = Сделать лобби публичным
## Lobby list

Open-lobby-list = Открыть список лобби
Join = Присоединиться
other-lobby = Другое лобби
No-public-lobbies-at-the-moment = Сейчас нет публичных лобби :(
Lobby-list-pending = Загрузка списка лобби...
Refresh = Поиск
Lobby-list = Список лобби

## Co-op settings and tooltips
apply_default_settings = Сбросить настройки игры
physics_damage = Урон от физических объектов
Local-health-perma = Личное здоровье без возрождения
Local-health-alt = Бегущее сердце → призрак через 90 с
ew-world = Генерация мира
ew-players = Настройки игроков
ew-perks = Перки
ew-pvp-mode = PvP по раундам
ew-duplicate = Дублировать синхронизируемые объекты
ew-duplicate-help = Разрешает повторное появление отдельных синхронизируемых объектов и событий. Не увеличивает число мобов на всём этаже.
ew-terraform = Разрушать ландшафт за пределами экрана
ew-terraform-help = Чёрные дыры и взрывы могут менять ландшафт в областях, которых сейчас не видно на экране.
ew-kummitus = Отключить призраков Куммитус у гостей
ew-kummitus-help = Запрещает появление призраков Куммитус из записей гостей. На хоста это не влияет.
ew-sampo = Передавать Сампо хосту
ew-sampo-help = Когда кто-то подбирает Сампо, оно достаётся хосту лобби.
ew-share-gold = Общий доход, личные траты
ew-share-gold-help = У каждого свои слитки. За подбор полную сумму получает каждый. За покупку или смену перков платит только покупатель. В PvP общий доход отключает кражу золота.
ew-homing = Наводить заклинания на игроков
ew-homing-help = Самонаводящиеся снаряды могут выбирать других игроков целью. Выключи, если это мешает коопу.
ew-pvp-no-steal = Начислять золото, не отбирая его
ew-pvp-no-steal-help = Награда за победу начисляется без списания у побеждённого.
ew-pvp-chest = Создавать сундук за победу
ew-pvp-chest-help = После победы в PvP-раунде появляется наградной сундук.
ew-pvp-timed = Таймер раунда и Святой горы
ew-pvp-timed-help = Ограничивает время на арене и в Святой горе.
ew-pvp-wait-time = Ждать таймера до конца раунда
ew-pvp-wait-time-help = Не переходить дальше, пока не истечёт таймер раунда.
ew-pvp-wait-players = Ждать игроков перед следующим раундом
ew-pvp-wait-players-help = Следующий раунд не начнётся, пока игроки не закончат текущий.
ew-spell-ban-help = Введи внутренние ID заклинаний через запятую, не русские названия. Пустое поле ничего не запрещает.
ew-spell-ban = Запрещённые заклинания
ew-perk-ban-help = Введи внутренние ID перков через запятую. Пустое поле ничего не запрещает.
ew-perk-ban = Запрещённые перки
ew-global-perks-help = Отключает раздачу по списку ID через запятую. Подобрать такой перк самому можно. Для перков других модов используй ID, указанные автором.
ew-global-perks = Общие перки
ew-pvp-steal-help = Доля золота побеждённого, из которой рассчитывается награда.
ew-pvp-steal = Сколько золота отбирать за убийство (%)
ew-pvp-time-hm-help = Сколько секунд можно провести в Святой горе.
ew-pvp-time-hm = Время в Святой горе (с)
ew-pvp-time-round-help = Сколько секунд длится раунд на арене.
ew-pvp-time-round = Время раунда (с)
ew-shared-health-help = У всех игроков один общий запас здоровья.
ew-local-health-help = У каждого своё здоровье. После смерти сразу появляется призрак, без сердца.
ew-local-health-alt-help = Через 90 с без помощи сердце станет призраком. Пока его несут, отсчёта нет. После броска даётся заново 90 с.
ew-local-health-perma-help = У каждого свой запас здоровья, но возрождения нет.
ew-health-per-player-help = Задаёт запас общего здоровья в расчёте на одного игрока.
ew-health-percent-lost-on-reviving-help = Какой процент от максимального здоровья теряет игрок при возрождении.
ew-global-hp-loss-help = При возрождении здоровье теряют все, а не только воскрешённый игрок.
ew-no-material-damage-help = Материалы не наносят урон форме, в которую превращается погибший игрок.
ew-physics-damage-help = Физические объекты могут наносить урон форме, в которую превращается погибший игрок.
ew-local-health-alternate-dont-run-help = Статуя возрождения остаётся на месте и не убегает.
ew-revive-on-drop-help = Брось сердце к видимой метке +. В мире одно возрождение на всю команду, у алтаря Святой горы — без ограничений. Личные сердца ОЗ остаются у каждого.
ew-connect-settings-debug-fixed-seed-help = Использует заданный сид для повторяемой генерации мира.
ew-connect-settings-seed-help = Число для генерации мира, когда включён фиксированный сид.
ew-connect-settings-enemy-hp-scale-help = Множитель здоровья врагов. Не увеличивает число мобов и количество золота.
ew-connect-settings-max-players-help = Максимальное число участников лобби, включая хоста.
ew-enable-friendly-fire-help = Разрешает игрокам напрямую наносить урон союзникам.
ew-player-have-same-starting-loadout-help = Выдаёт каждому одинаковые стартовые предметы в новом забеге.
ew-have-perk-pools-be-independent-of-each-other-help = У каждого игрока свой набор перков на пьедесталах. Кто получит эффект при подборе, задаёт список «Общие перки».
ew-apply-default-settings-help = Возвращает игровые настройки на этой вкладке к значениям по умолчанию.
ew-pvp-help = Соревновательные раунды, в которых игроки сражаются друг с другом.
ew-voice-dropoff-help = Чем выше значение, тем быстрее затихают голоса вдали.
ew-voice-dropoff = Затухание голоса с расстоянием
ew-voice-range-help = Предельное расстояние, с которого слышны голоса в режиме связи по близости.
ew-voice-range = Дальность голоса
ew-voice-in-volume-help = Громкость твоего микрофона в голосовом чате.
ew-voice-in-volume = Громкость микрофона
ew-voice-out-volume-help = Как громко ты слышишь других игроков.
ew-voice-out-volume = Громкость голосового чата
ew-voice-loopback = Прослушивать свой микрофон
ew-voice-loopback-help = Воспроизводит звук твоего микрофона для проверки.
ew-voice-global = Голос без ограничения расстояния
ew-voice-global-help = Твой голос слышат даже игроки далеко от тебя.
ew-voice-ptt = Говорить по нажатию клавиши
ew-voice-ptt-help = Клавиша настраивается в Noita. По умолчанию это T.
ew-voice-player-position = Считать расстояние от персонажа
ew-voice-player-position-help = Расстояние для голосовой связи считается от персонажа, а не от камеры.
ew-voice-mute-in = Заглушить микрофон
ew-voice-mute-in-help = Другие игроки не будут слышать твой микрофон.
ew-voice-mute-poly = Заглушать микрофон при полиморфе
ew-voice-mute-poly-help = Не передаёт твой голос, пока персонаж превращён полиморфом.
ew-voice-mute-dead = Заглушать микрофон после смерти
ew-voice-mute-dead-help = Не передаёт твой голос, пока персонаж мёртв.
ew-voice-mute-out = Заглушить голоса других игроков
ew-voice-mute-out-help = Выключает голоса игроков, но не звук игры.
ew-voice-disabled = Отключить голосовой чат
ew-voice-disabled-help = Полностью отключает голосовой чат прокси.
ew-voice-input-device = Устройство ввода
ew-voice-output-device = Устройство вывода
ew-voice-device-none = Нет
ew-voice-defaults = Сбросить настройки звука
ew-voice-defaults-help = Возвращает настройки голосового чата к значениям по умолчанию.
ew-tab-lobby = Лобби
ew-tab-game = Настройки игры
ew-tab-voice = Голосовой чат
ew-tab-map = Карта чанков
ew-tab-noita-log = Журнал Noita
ew-tab-proxy-log = Журнал прокси
ew-tab-connection = Подключение
ew-tab-bans = Список блокировок
ew-tab-mods = Список модов
ew-lobby-players = Участники лобби
ew-back-out = Выйти из лобби…
ew-back-out-help = Перед выходом появится подтверждение. Esc отменяет выход.
ew-leave-title = Выйти из лобби?
ew-leave-host = Вы хост. Если вы выйдете, все участники потеряют связь с этой сессией.
ew-leave-guest = Вы отключитесь от хоста. Остальные игроки останутся в лобби.
ew-leave-running = Noita ещё запущена. После выхода игра перестанет синхронизироваться.
ew-leave-stay = Остаться
ew-leave-confirm = Выйти из лобби
ew-lobby-not-created = Лобби ещё не создано
ew-save-colors = Сохранить цвета
ew-colors-restart = Нужен перезапуск Noita
ew-pending = Настройки применятся после завершения забега
ew-lobby-no-join = Запретить вход новым игрокам
ew-lobby-no-join-help = Новые игроки не смогут зайти в это лобби.
ew-lobby-no-send-map = Не отправлять игрокам карту чанков
ew-lobby-no-send-map-help = Хост не отправляет гостям вспомогательную карту прокси. Мир игры продолжает синхронизироваться.
ew-lobby-no-save-map = Не сохранять карту чанков
ew-lobby-no-save-map-help = Оставь включённым, чтобы ограничить расход ОЗУ и видеопамяти в длинных забегах. Сохранения прогресса это не выключает.

## Local setup and appearance tooltips
ew-host-config = Настройки хоста
ew-host-config-help = Показать или скрыть правила, с которыми ты будешь создавать забег.
ew-audio-config = Настройки звука
ew-audio-config-help = Показать или скрыть голосовой чат и выбор аудиоустройств.
ew-close-proxy = Закрыть прокси
ew-close-proxy-help = Закрывает программу прокси.
ew-allow-friends = Разрешить вход друзьям Steam
ew-allow-friends-help = Если лобби не публичное, друзья Steam могут найти его и подключиться. При выключенной галке лобби закрытое.
ew-no-nickname = Ник не задан
ew-nickname = Никнейм
ew-nickname-help = Имя, которое видят другие игроки. Если оно не задано, берётся имя из Steam, когда оно доступно.
ew-public-lobby-help = Показывает лобби в общем списке. Имеет приоритет над доступом только для друзей.
ew-local-autostart-help = Запускает Noita автоматически, когда прокси готов и может запустить игру.
ew-local-gog-help = Режим совместимости для версии GOG. У всех участников должен быть один режим; после изменения перезапусти прокси.
ew-local-ports-help = Прокси сам выбирает свободный локальный порт. С этой галкой запускай Noita через прокси.
ew-steam-host-help = Создаёт лобби Steam с текущими настройками хоста.
ew-steam-clipboard-help = Читает код лобби из буфера обмена и подключается.
ew-steam-lobbies-help = Показывает открытые лобби, совместимые с версией этого прокси.
ew-steam-code-connect-help = Подключается к лобби Steam по коду из поля.
ew-ip-host-help = Создаёт лобби по IP, без общего списка Steam.
ew-ip-connect-help = Подключается к хосту по введённому IP или имени сервера.
ew-start-game-help = Запускает Noita с параметрами подключения к этому лобби.
ew-colors-save-help = Сохраняет внешность для текущего лобби. Чтобы увидеть цвета у себя в игре, перезапусти Noita.
ew-steam-code-help = Вставь сюда код приглашения в лобби Steam.
ew-ip-address-help = Адрес сервера, например 192.168.1.2:5123. Адрес 127.0.0.1 ведёт на ваш компьютер.
ew-hue-help = Меняет оттенок выбранного цвета, а если ничего не выбрано, всех цветов сразу.
ew-colors-default-help = Возвращает стандартные цвета и оттенок. Украшения за достижения не меняет.
ew-color-main-help = Выбрать основной цвет одежды.
ew-color-alt-help = Выбрать дополнительный цвет одежды.
ew-color-arm-help = Выбрать цвет правой руки.
ew-color-forearm-help = Выбрать цвет левой руки.
ew-color-cape-help = Выбрать основной цвет плаща.
ew-color-edge-help = Выбрать цвет края плаща.
ew-color-invert = Инвертировать обводку
ew-color-invert-help = Инвертирует обводку спрайта персонажа.
ew-look-crown-help = Показывает открытую корону на персонаже.
ew-look-amulet-help = Показывает открытый амулет на персонаже.
ew-look-gem-help = Показывает открытый самоцвет на персонаже.
ew-color-picker-help = Выбери оттенок и яркость палитрой или задай точные значения RGB.
ew-input-device-help = Выбери микрофон, который будет использовать прокси.
ew-output-device-help = Выбери устройство, через которое слышно других игроков.

ew-revive-rules = Возрождение: брось сердце к метке
ew-rules-current = Текущий забег: применённые настройки
ew-rules-next = Следующий забег: ожидают применения
ew-rules-next-host = Эти изменения применятся только после завершения текущего забега.
ew-rules-wait-host = Ожидаем настройки текущего забега от хоста…
ew-rules-guest-current = Эти настройки уже применил хост. У гостей они только для просмотра.
ew-rules-guest-different = Хост изменил настройки для следующего забега. В текущем действуют настройки ниже.

ew-seed-retry = Сид или связь обновлены. Закройте Noita и снова запустите её из этого лобби, когда хост готов.

ew-integrity-verified = Файлы мода: совпадают
ew-integrity-mismatch = Файлы мода: не совпадают
ew-integrity-unverified = Файлы мода: не проверены
ew-integrity-ready = Файлы мода участников проверены
ew-integrity-recheck = Перепроверить файлы мода
ew-integrity-explain = SHA-256 поставляемых файлов мода. Информационная проверка, не античит.

foxy-protocol-version = Несовместимый сетевой протокол. Установите одинаковую сборку Foxy Noita Co-op на всех ПК.
foxy-protocol-recovery = Целостность сеанса не подтверждена. Передача игровых действий остановлена.
foxy-protocol-peer = Синхронизация с отдельным участником остановлена. Перезапускать свою игру из-за этого не нужно.
foxy-lobby-owner = Steam показывает другого хоста. Проверьте код у исходного хоста.
foxy-lobby-unverified = Steam не подтвердил состав лобби. Можно запросить повторный вход.
foxy-steam-offline = Steam не в сети. После входа повторим подключение.
foxy-lobby-verifying = Проверяем исходное лобби, хоста и версию мода.
foxy-route-wait = Нет связи ни с одним игроком. Пробуем подключиться автоматически.
foxy-retry-lobby = Повторить вход в это лобби
foxy-protocol-waiting = Восстанавливаем связь с хостом. Дождитесь подтверждения перед покупкой или подбором.
foxy-map-retry = Другой мир. Откройте сохранение этого этапа или начните новый забег вместе. Лобби сохранено.
foxy-resync-request = Отключить мою игру и заново запросить состояние у хоста
foxy-resync-wait = Старая Noita отключена от прокси. Поставьте её на паузу и дождитесь ответа хоста. Не закрывайте прокси. Последние действия не подтверждены.
foxy-resync-relaunch = Хост подтвердил забег. Закройте старое окно Noita. На вкладке «Лобби» нажмите «Запустить Noita». Проверьте последние покупки, золото и предметы.
foxy-resync-old-running = Старая Noita ещё открыта. Закройте её, чтобы появилась кнопка запуска.
foxy-resync-blocked = Запросить состояние у хоста пока не удалось. Закройте старую Noita и повторите запрос. Если ошибка останется, уточните у хоста код или адрес для повторного входа.
foxy-resync-delayed = Если хост подтвердил, что забег продолжается, и автоматический вход не помог, уточните код лобби или адрес. Закройте старую Noita, выйдите из лобби и подключитесь снова.

foxy_bundle_help = Обновления
foxy_bundle_instructions = Закройте Noita и прокси. Распакуйте полный архив Foxy Noita Co-op в новую папку. Все участники должны выбрать одну версию. В Windows запустите START-WINDOWS.exe, в Linux откройте START-LINUX.desktop или START-LINUX.sh. Установщик проверит файлы и сохранит предыдущий мод.
foxy_install_required = Проверьте путь к игре. В выбранной папке нет полного мода для этой версии Foxy Noita Co-op.
foxy_verify_mod = Проверка файлов Foxy Noita Co-op…
foxy_enable_offer = Можно включить мод вручную в игре. Если хотите настроить его здесь, сначала закройте Noita. Прокси сохранит резервные копии двух XML-файлов, включит quant.ew и отключит ограничения модов и однопоточную загрузку.
foxy_enable_backup = Включить с резервной копией
foxy_enable_skip = Настрою в игре
foxy_backup_location = Расположение резервной копии
foxy_config_error = Не удалось применить настройки. Проверьте доступ к файлам или включите мод вручную.
foxy_checkpoint_error = Ошибка записи данных мира. Проверьте свободное место и доступ к папке сохранений прокси.
foxy_profile_error = Не удалось прочитать или сохранить профиль. Исходный файл оставлен на месте.
foxy_steam_offline = Steam недоступен. Проверьте вход в Steam или выберите прямое подключение.
foxy_launch_error = Не удалось запустить Noita. Проверьте путь к игре и настройки запуска.
foxy_direct_info = QUIC измеряет задержку и потери на прямой связи с этим игроком. У гостя эти данные есть только для хоста. Счётчики начинаются заново при смене соединения.
foxy-quic-rtt = Задержка QUIC (RTT)
foxy-quic-loss = Потеряно / отправлено пакетов QUIC
foxy-quic-window = Окно перегрузки QUIC
ew-color-write = Не удалось сохранить облик игрока.
ew-no-microphone = Микрофон недоступен. Проверьте устройство ввода в настройках перед входом.
ew-no-output = Нет доступа к выбранному устройству воспроизведения.
ew-peer-volume = Громкость игрока
ew-refresh-devices = Обновить список устройств
ew-system-device = По умолчанию в системе
foxy-log-unavailable = Журнал недоступен.
foxy-log-history = Запуск
foxy-log-copy = Скопировать текст
foxy-log-tail = Показан конец журнала
foxy-clipboard-error = Не удалось получить доступ к буферу обмена.
foxy-link-heading = Моё подключение
foxy-link-guest = Гость
foxy-link-rtt = Задержка до хоста (RTT)
foxy-link-worst = Наибольший RTT до игроков
foxy-link-connected = На связи
foxy-link-loss = Потери QUIC за соединение
foxy-link-silence = С последнего пакета хоста
foxy-link-unsent = Моя очередь · возраст
foxy-link-flight = Всего ждёт подтверждения
foxy-link-wait = Ждём свежих измерений…
foxy-link-copy = Скопировать сводку
foxy-link-private = Только показатели связи. Без имён, ID, адресов и строк из журнала.
foxy-link-copied = Скопировано

foxy-net-heading = Очереди Foxy Noita Co-op
foxy-motion-limit = Обновлений позиции в секунду
foxy-motion-auto = Авто
foxy-motion-hint = Только для этого компьютера. Меньший предел экономит трафик, но движение у других игроков может стать менее плавным. Смена слота и нажатия кнопок идут без этого ограничения.
foxy-net-scope = Показаны исходящие данные. Подтверждение приходит от прокси игрока. Повторы и время без ответа не равны проценту потерь.
foxy-net-no-peers = Нет подключённых участников.
foxy-net-failed = Ошибка синхронизации
foxy-net-recovering = Восстановление связи
foxy-net-joining = Подключение…
foxy-net-busy = Снижена частота обновлений
foxy-net-ok = На связи
foxy-net-unsent = В очереди · возраст
foxy-net-flight = Ждёт подтверждения
foxy-net-oldest = Возраст старейших данных
foxy-net-silence = С последнего пакета
foxy-net-retries = Повторные отправки
foxy-net-merged = Объединено снимков
foxy-bytes = Б
foxy-ms = мс
foxy-steam-scope = Steam отдельно оценивает доставку пакетов по порядку. Прочерк означает, что измерения пока нет.
foxy-steam-ping = Задержка Steam
foxy-steam-local = Качество на этом ПК
foxy-steam-remote = Качество у игрока
foxy-steam-in = Приём, Б/с
foxy-steam-out = Отправка, Б/с
foxy-steam-rate = Лимит отправки, Б/с
foxy-steam-unreliable = Без гарантий в очереди, Б
foxy-steam-reliable = С гарантией в очереди, Б
foxy-steam-unacked = Без подтверждения, Б
foxy-steam-wait = Ожидание входящего соединения
foxy-steam-no-data = Связь есть, статистика недоступна.
foxy-guide-title = Перед началом
foxy-guide-mode = Режим хоста
foxy-guide-match = У всех участников должна быть одна сборка Foxy Noita Co-op.
foxy-friendly-active = Включён огонь по своим
foxy-guide-share = Передайте друзьям код лобби Steam или адрес сервера. Запустите Noita, когда прокси будет готов.
foxy-guide-net = При обрыве проверьте вкладку «Подключение» и дождитесь восстановления перед покупкой.
foxy-name = Игрок
foxy-reset = Сброс
foxy-reset-help = Сбросить настройки лобби и языка. Пути, сохранения и внешность останутся без изменений.
foxy-lobbies-error = Не удалось получить список лобби.
foxy-new-code = Код лобби от более новой версии. Установите одинаковую сборку на всех компьютерах.
foxy-net-stopped = Сетевой поток остановился.
foxy-restart-error = Не удалось перезапустить прокси.
foxy-unban = Снять блокировку
foxy-kick = Исключить
foxy-ban = Бан
foxy-mods = Моды
foxy-bind-error = Не удалось создать прямое лобби. Проверьте, свободен ли UDP-порт 5123.
foxy-connect-error = Не удалось подключиться. Проверьте адрес хоста и доступность соединения.
foxy-address-error = Адрес сервера не распознан. Укажите IP или имя сервера и порт через двоеточие.
foxy-copy-error = Не удалось скопировать код автоматически. Скопируйте его из поля ниже.
perma_death = Без возрождения
game_mode_Shared = Общее здоровье
game_mode_LocalNormal = Личные ОЗ · призрак сразу
game_mode_LocalPermadeath = Личное здоровье без возрождения
game_mode_LocalAlternate = Бегущее сердце → призрак через 90 с
game_mode_PvP = PvP
foxy-bridge-custom = Запустите Noita кнопкой в этом окне. Локальный адрес игры
foxy-mods-source = По запросу игрок передаёт названия включённых модов из профиля. Список обновляется при входе в лобби и запуске игры. Проверка файлов мода выполняется отдельно.
foxy-mods-wait = Ожидание ответа игрока…
foxy-mods-retry = Обновить список
foxy-mods-empty = Игрок не передал названий. Список пуст или профиль игры недоступен.
foxy-mods-timeout = Ответа пока нет. Проверьте соединение или повторите запрос.
ew-team-owner = Взрывоопасное золото действует только на слитки владельца. Оно не даёт общей защиты от взрывов.
ew-team-no-explosive = Убрать взрывоопасное золото из выбора
ew-team-copy = Отмеченные перки получает вся команда. Один и тот же уровень от разных игроков не складывается.
ew-team-recommended = Рекомендуемые
ew-team-personal = Все личные
ew-team-list = Выбрать общие
ew-team-optional = Влияние на мир
ew-team-world = Меняют поведение врагов или количество крови. Даже личный перк может косвенно повлиять на общий мир.
ew-team-exceptions = Не раздавать эти ID
ew-team-banned = Перк исключён из выбора
ew-team-order = Упорядоченность
ew-team-income = Жадность
ew-team-keep = Вечное золото
ew-team-trick = Хитроумие и жадность
ew-team-blood = Больше кровавого золота
ew-team-shop = Дополнительный предмет в Святой горе
ew-team-peace = Мир с богами
ew-team-infinite = Неограниченные заклинания
ew-team-love = Больше любви
ew-team-hate = Больше ненависти
ew-team-gore = Больше крови
ew-review-kick = Исключить игрока?
ew-review-ban = Заблокировать игрока?
ew-review-expired = Игрок вышел или время подтверждения истекло. Выбери игрока снова.
ew-review-back = К лобби
ew-review-cancel = Отмена
ew-kick-info = Соединение прервётся. Игрок сможет войти снова, если вход открыт.
ew-ban-info = Этот ID не сможет войти в текущее лобби до снятия блокировки. При прямом подключении новый сеанс может получить другой ID.

# Heart
game_mode_LocalHeartOnly = Бегущее сердце без превращения
foxy-heart-only-help = После смерти остаётся сердце. Оно не превратится в призрака, сколько бы времени ни прошло.
foxy-heart-still-timed = Стоящее сердце → призрак через 90 с
foxy-heart-still-only = Стоящее сердце без превращения
foxy-heart-lobby-timed = Сердце → призрак через 90 с
foxy-heart-lobby-only = Сердце без превращения
foxy-heart-current = Сейчас в игре

# Signed Foxy releases
fox-updates = Обновления
fox-update-explain = Лаунчер проверит подпись релиза на GitHub и скачает только нужные компоненты. Обновляйте группу между забегами.
fox-update-launcher = Для обновления откройте Foxy Noita Co-op через стартер из комплекта.
fox-update-offer = Подписанная версия
fox-update-allow = Принимать подписанные обновления от хоста в этом лобби
fox-update-busy = Игра запущена. Загрузка приостановлена до выхода из Noita.
fox-download-ready = Обновление готово
fox-update-restart = Закройте игру и прокси. При следующем запуске стартер переключится на проверенную версию. Для возврата запустите его с --rollback.
fox-update-check = Проверяем подпись и версию…
fox-update-current = В выбранном канале нет более новой версии.
fox-update-cancel = Отменить загрузку
fox-update-error = Не удалось получить или проверить файлы. Установленная версия сохранена. Повторите попытку, чтобы продолжить загрузку.
fox-update-group = Обновить группу
fox-update-local = Проверить и скачать обновление
fox-update-take = Принять и скачать
fox-update-guests = Участники сами подтверждают версию и скачивают файлы с GitHub. Хост передаёт только подписанное предложение.
fox-update-preview = Включать тестовые версии
fox-update-full = Скачать новую версию целиком
fox-update-repair = Чтобы восстановить файлы мода, закройте Noita и прокси, затем снова запустите стартер из распакованного комплекта. Если повреждён сам комплект, распакуйте ZIP с GitHub в новую папку.
fox-update-received = Файлы
fox-update-metadata = Сведения о версии
fox-update-parts = Компонентов
fox-update-verify = Проверяем файлы и готовим следующий запуск…
fox-update-retry = Повторить загрузку
