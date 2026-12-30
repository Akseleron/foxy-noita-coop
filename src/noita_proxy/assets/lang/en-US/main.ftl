connect_steam = Connect using steam
connect_steam_create = Create lobby
connect_steam_connect = Connect to lobby in clipboard
connect_steam_workaround_label = You can also paste the code here, including on Wayland.
connect_steam_connect_2 = Join by code
connect_steam_connect_invalid_lobby_id = Invalid lobby code.

connect_ip = Connect using ip

lang_picker = Choose a language

button_confirm = Confirm
button_continue = Continue
button_retry = Retry
button_select_again = Select again
button_back = Back

button_set_lang = Select language
button_open_project = Open Foxy Noita Co-op on GitHub

modman = Mod manager
modman_found_automatically = Found a path automatically:
modman_use_this = Use this one
modman_select_manually = Select manually
modman_path_to_exe = Select path to noita.exe
modman_invalid_path = This path is not valid
modman_another_path = Select a different path

player_host = Host
player_me = Me
player_player = Player

noita_not_yet = Not yet ready. Please wait before starting noita.
noita_can_connect = Awaiting Noita connection. It's time to start new game in Noita now!
noita_connected = Local Noita instance connected.

netman_save_lobby = Save lobby id to clipboard
netman_show_settings = Show settings screen
netman_apply_settings = Apply settings to be used in the next run
apply_default_settings = Resets settings to default

ip_note = The host’s UDP port must be reachable for a direct connection. Default port 5123.
ip_connect = Connect to IP
ip_host = Create a server

error_occured = An error occured:
error_missing_version_field = Lobby does not have a version field. The lobby was created by an old proxy version.
error_version_mismatch = Lobby was created by proxy with a different version: { $remote_version }. You have { $current_version } currently installed.
error_lobby_does_not_exist = Lobby does not exist. ensure your steam networking settings above mina color picker in main menu match the hosts.

launcher_already_started = Noita is already started.
launcher_no_command = Can't start noita: no launch command.
launcher_no_command_2 = Launch command can be specified with --launch-cmd <command> option.
launcher_no_command_3 = You can put `noita_proxy --launch-cmd "%command%"` in steam's launch options to intercept whatever command steam uses to start the game.
launcher_start_game = Start noita
launcher_end_run = End run
launcher_end_run_confirm = Confirm
launcher_only_when_awaiting = Can only launch the game in "waiting for noita connection" state.

connect_settings = Game settings
connect_settings_debug = Debug settings
connect_settings_debug_en = Debug/cheat mode
connect_settings_debug_fixed_seed = Use fixed seed
connect_settings_seed = Seed:
connect_settings_max_players = Max players
connect_settings_wsv = World sync version to use:
connect_settings_player_tether = Player tether enabled
connect_settings_player_tether_desc = Player tether: Teleports clients to host if they get far enough.
connect_settings_player_tether_length = Tether length
connect_settings_item_dedup = Deduplicate (sync) items spawned by world generation.
connect_settings_enemy_hp_scale = Enemy hp scale.
connect_settings_local = Local settings
connect_settings_autostart = Start the game automatically

## Game settings

Player-have-same-starting-loadout = Players have the same starting loadout
connect_settings_spacewars = Allow using steam networking even if you don't have the game on steam, in case you have the gog version of the game. All players need this ticked to work, restart proxy to take effect
Health-per-player = Health per player
Enable-friendly-fire = Enable friendly fire, allows picking teams in game settings
Have-perk-pools-be-independent-of-each-other = Individual perk choices in the Holy Mountain
Amount-of-chunks-host-has-loaded-at-once-synced-enemies-and-physics-objects-need-to-be-loaded-in-by-host-to-be-rendered-by-clients = Amount of chunks host has loaded at once, synced enemies and physics objects need to be loaded in by host to be rendered by clients
local_health_desc_1 = Every player has their own health, run ends when all player are dead.
local_health_desc_2 = There is a respawn mechanic.
Health-percent-lost-on-reviving = Percent of Max HP lost on reviving
global_hp_loss = Lose HP globally
local_health_alternate_dont_run = Keep the heart stationary
revive_on_drop = Revival heart target rules
no_material_damage = No material damage
perma_death = Perma death
physics_damage = Physics damage
shared_health_desc_1 = Health is shared, but scales with player count.
shared_health_desc_2 = Percentage-based damage and full heals are adjusted.
shared_health_desc_3 = The original mode.
Local-health = Personal HP · instant ghost
Local-health-alt = Running heart → ghost after 90 s
Local-health-perma = Local health perma death
Shared-health = Shared health
Game-mode = Game mode
world-sync-is-pixel-sync-note = Note: World sync refers to the part that syncs pixels(materials) of the world. Enemies and other entities aren't affected by this.
Higher-values-result-in-less-performance-impact = Higher values result in less performance impact.
World-will-be-synced-every-this-many-frames = World will be synced every this many frames.

## Savestate

New-game = New game
Continue = Continue
savestate_desc = Savestate from a previous run has been detected. Do you wish to continue that run, or to start a new game (and reset the savestate)?
An-in-progress-run-has-been-detected = An in-progress run has been detected.

## Player appearance

Gem = Gem
Amulet = Amulet
Crown = Crown
Cape-edge-color = Cape edge color
Cape-color = Cape color
Forearm-color = Forearm color
Arm-color = Arm color
Alt-color = Alt color
Main-color = Main color
Reset-colors-to-default = Reset colors to default
Shift-hue = Shift hue

## Connected

Show-debug-info = Show debug/connection info
hint_spectate = Use [',' or d-pad-left] and ['.' or d-pad-right] keys to spectate over other players. '/' for self
hint_ping = [Middle mouse button or right thumb stick] spawns a ping
Show-debug-plot = Show debug plot
Record-everything-sent-to-noita = Record EVERYTHING sent to noita.

## IP Connect

ip_could_not_connect = Connection failed. Verify the host address and install the same Foxy Noita Co-op build on all peers.
ip_wait_for_connection = Connecting to ip...
## Info

Info = Info
## Local settings

connect_settings_random_ports = Don't use a predetermined port. Makes things a bit more robust and allows multiple proxies to be launched on the same computer, but Noita will have to be launched through the proxy.

## UX settings

ping-note = Ping arrow parameters
ping-lifetime = Ping arrow lifetime in seconds.
ping-scale = Ping arrow size.
ping-lifetime-tooltip = This parameter changes how much frames (seconds*60, since game is supposed to run 60 fps?) ping arrow lives. Range: 0-60 seconds.
ping-scale-tooltip = This parameter changes size of ping arrow. I dont know which units it is, but range is 0-1.5 units.

hide-cursors-checkbox = Disable others' cursors
hide-cursors-checkbox-tooltip = Sometimes you can confuse your friends' cursors with yours. In that case, you can disable them altogether with this checkbox.
## Steam connect

Switch-mode-and-restart = Switch mode and restart
Make-lobby-public = Make lobby public
## Lobby list

Open-lobby-list = Open lobby list
Join = Join
other-lobby = Other lobby
No-public-lobbies-at-the-moment = No public lobbies at the moment :(
Lobby-list-pending = Lobby list pending...
Refresh = Refresh
Lobby-list = Lobby list

## Gamemode names

game_mode_Shared = Shared health
game_mode_LocalNormal = Personal HP · instant ghost
game_mode_LocalPermadeath = Local health (Permadeath)
game_mode_LocalAlternate = Running heart → ghost after 90 s
game_mode_PvP = PvP

## Co-op settings and tooltips
ew-world = World generation
ew-players = Player settings
ew-perks = Perks
ew-pvp-mode = Round-based PvP mode
ew-duplicate = Duplicate synced entities
ew-duplicate-help = Allows some synchronised world events and objects to trigger more than once. Does not uniformly increase enemy spawns.
ew-terraform = Terrain effects in unseen chunks
ew-terraform-help = Lets black holes and explosions affect terrain in parts of the world not visible on screen.
ew-kummitus = Disable Kummitus for guests
ew-kummitus-help = Prevents Kummitus ghosts from spawning from guest players’ records. The host’s Kummitus is unaffected.
ew-sampo = Give the Sampo to the host
ew-sampo-help = When a player collects the Sampo, award it to the lobby host.
ew-share-gold = Shared income, personal spending
ew-share-gold-help = Each player has their own nuggets. Every pickup pays everyone the full amount. Only the buyer pays for a purchase or perk reroll. Shared income disables gold theft in PvP.
ew-homing = Allow homing to target players
ew-homing-help = Enables homing projectiles to also target other players. Leave off to avoid unintended targeting.
ew-pvp-no-steal = Award gold without stealing
ew-pvp-no-steal-help = The winner gets the PvP gold reward without taking it from the defeated player.
ew-pvp-chest = Spawn a chest on victory
ew-pvp-chest-help = Spawns a reward chest for winning a PvP round.
ew-pvp-timed = Timed rounds and Holy Mountains
ew-pvp-timed-help = Use a time limit for the arena and the Holy Mountain.
ew-pvp-wait-time = Wait for the timer before ending the round
ew-pvp-wait-time-help = Wait for the round timer before advancing.
ew-pvp-wait-players = Wait for players before the next round
ew-pvp-wait-players-help = Wait for players to finish before starting the next round.
ew-spell-ban-help = Enter internal spell IDs separated by commas, not translated names. An empty field bans nothing.
ew-spell-ban = Banned spells
ew-perk-ban-help = Enter internal perk IDs separated by commas. An empty field bans nothing.
ew-perk-ban = Banned perks
ew-global-perks-help = Enter comma-separated IDs to prevent sharing. Players can still pick them up. For modded perks use the IDs supplied by their author.
ew-global-perks = Shared perks
ew-pvp-steal-help = Sets the percentage of the defeated player’s gold used for the PvP reward.
ew-pvp-steal = Gold taken on a kill (%)
ew-pvp-time-hm-help = Sets how many seconds are available in the Holy Mountain.
ew-pvp-time-hm = Time in the Holy Mountain (s)
ew-pvp-time-round-help = Sets how many seconds the arena round lasts.
ew-pvp-time-round = Round time (s)
ew-shared-health-help = All players draw from a single health pool.
ew-local-health-help = Each player has their own health. Death immediately creates a ghost without a heart.
ew-local-health-alt-help = After 90 s unattended, the heart becomes a ghost. Carrying stops the timer. Dropping starts a fresh 90 s.
ew-local-health-perma-help = Each player has separate health, but cannot be revived.
ew-health-per-player-help = Changes the size of the shared health pool per player.
ew-health-percent-lost-on-reviving-help = Percentage of maximum health lost when a player revives.
ew-global-hp-loss-help = Apply revival health loss to everyone instead of only the revived player.
ew-no-material-damage-help = Disables material damage for the transformed revival form.
ew-physics-damage-help = Allows physics objects to damage the transformed revival form.
ew-local-health-alternate-dont-run-help = Keep the revival statue in place rather than letting it run away.
ew-revive-on-drop-help = Throw the heart at a visible + marker. Each world marker revives once for the team. The Holy Mountain altar has unlimited revivals. Each player keeps their own HP pickups.
ew-connect-settings-debug-fixed-seed-help = Uses the entered seed to reproduce the same world generation.
ew-connect-settings-seed-help = Number used for world generation when the fixed seed is enabled.
ew-connect-settings-enemy-hp-scale-help = Multiplies enemy health. Does not add enemies or increase gold.
ew-connect-settings-max-players-help = Maximum number of players allowed to join this lobby, including the host.
ew-enable-friendly-fire-help = Allows players to damage teammates directly.
ew-player-have-same-starting-loadout-help = Gives players identical items when a new run starts.
ew-have-perk-pools-be-independent-of-each-other-help = Each player sees their own selection on the pedestals. Team perks determine who receives the effect on pickup.
ew-apply-default-settings-help = Resets the game settings on this page to their defaults.
ew-pvp-help = Competitive rounds; players fight each other.
ew-voice-dropoff-help = Higher values make distant voices quieter faster.
ew-voice-dropoff = Voice distance falloff
ew-voice-range-help = Maximum distance at which proximity voice is audible.
ew-voice-range = Voice range
ew-voice-in-volume-help = Controls the volume of your microphone for voice chat.
ew-voice-in-volume = Microphone volume
ew-voice-out-volume-help = Changes how loudly you hear other players.
ew-voice-out-volume = Voice playback volume
ew-voice-loopback = Hear your microphone
ew-voice-loopback-help = Plays your own microphone back to you so you can test it.
ew-voice-global = Global voice chat
ew-voice-global-help = Lets your voice be heard even when players are far apart.
ew-voice-ptt = Push to talk
ew-voice-ptt-help = Set the key in Noita. The default key is T.
ew-voice-player-position = Use player position for voice
ew-voice-player-position-help = Calculate voice proximity from the player rather than the camera.
ew-voice-mute-in = Mute microphone
ew-voice-mute-in-help = Stops sending your voice to other players.
ew-voice-mute-poly = Mute microphone while polymorphed
ew-voice-mute-poly-help = Stops sending your voice while your character is transformed by polymorph.
ew-voice-mute-dead = Mute microphone while dead
ew-voice-mute-dead-help = Stops sending your voice while your character is dead.
ew-voice-mute-out = Mute incoming voice
ew-voice-mute-out-help = Turns off playback of other players’ voices, not the game audio.
ew-voice-disabled = Disable voice chat
ew-voice-disabled-help = Disables the proxy’s voice chat.
ew-voice-input-device = Input device
ew-voice-output-device = Output device
ew-voice-device-none = None
ew-voice-defaults = Reset voice settings
ew-voice-defaults-help = Restore the default voice settings.
ew-tab-lobby = Lobby
ew-tab-game = Game Settings
ew-tab-voice = VoIP Settings
ew-tab-map = Chunk Map
ew-tab-noita-log = Noita Log
ew-tab-proxy-log = Proxy Log
ew-tab-connection = Connection Info
ew-tab-bans = Ban List
ew-tab-mods = Mod List
ew-lobby-players = Players in lobby
ew-back-out = Leave lobby…
ew-back-out-help = You’ll be asked to confirm. Press Esc to stay.
ew-leave-title = Leave the lobby?
ew-leave-host = You’re the host. Leaving will disconnect everyone from this session.
ew-leave-guest = You’ll disconnect from the host. Other players will stay in the lobby.
ew-leave-running = Noita is still running. Your game will stop syncing when you leave.
ew-leave-stay = Stay
ew-leave-confirm = Leave lobby
ew-lobby-not-created = No lobby created yet
ew-save-colors = Save colors
ew-colors-restart = Requires a Noita restart
ew-pending = Settings apply after the current run ends
ew-lobby-no-join = Block new players from joining
ew-lobby-no-join-help = Prevents additional players from entering this lobby.
ew-lobby-no-send-map = Do not send the chunk map to players
ew-lobby-no-send-map-help = The host does not send the optional proxy map to guests. World synchronization continues.
ew-lobby-no-save-map = Do not save the chunk map
ew-lobby-no-save-map-help = Keep enabled to limit RAM and VRAM growth during long runs. Does not disable game progress saves.

## Local setup and appearance tooltips
ew-host-config = Host settings
ew-host-config-help = Show or hide the rules you will use when hosting a run.
ew-audio-config = Audio settings
ew-audio-config-help = Show or hide voice chat and audio device settings.
ew-close-proxy = Close Proxy
ew-close-proxy-help = Exit the proxy.
ew-allow-friends = Allow Steam friends
ew-allow-friends-help = If the lobby is not public, Steam friends can find and join it. If off, the lobby is private.
ew-no-nickname = No nickname chosen
ew-nickname = Nickname
ew-nickname-help = Name shown to other players. Defaults to your Steam display name when available.
ew-public-lobby-help = Lists the lobby publicly. This option takes priority over friends-only visibility.
ew-local-autostart-help = Starts Noita automatically when this proxy is ready and a launch command is available.
ew-local-gog-help = Compatibility mode for the GOG edition. Everyone must use the same mode; restart the proxy after changing it.
ew-local-ports-help = Selects an available local port automatically. Launch Noita from the proxy when enabled.
ew-steam-host-help = Create a Steam lobby with your current host settings.
ew-steam-clipboard-help = Read a lobby code from the clipboard and join it.
ew-steam-lobbies-help = Show public lobbies compatible with this proxy version.
ew-steam-code-connect-help = Join the Steam lobby whose code you entered.
ew-ip-host-help = Start an IP lobby without using the Steam lobby list.
ew-ip-connect-help = Join the host at the IP address or hostname you entered.
ew-start-game-help = Start Noita with the connection settings for this lobby.
ew-colors-save-help = Saves your current appearance for this lobby. Restart Noita to see it in your game.
ew-steam-code-help = Paste the Steam lobby invitation code here.
ew-ip-address-help = Enter the host address and port if needed.
ew-hue-help = Shifts the selected color’s hue, or all colors if no slot is selected.
ew-colors-default-help = Resets color values and hue without changing achievement cosmetics.
ew-color-main-help = Choose the main color of the outfit.
ew-color-alt-help = Choose the secondary color of the outfit.
ew-color-arm-help = Choose the arm color.
ew-color-forearm-help = Choose the forearm color.
ew-color-cape-help = Choose the main cape color.
ew-color-edge-help = Choose the cape edge color.
ew-color-invert = Invert outline
ew-color-invert-help = Inverts the outline of your character sprite.
ew-look-crown-help = Show the unlocked crown on your character.
ew-look-amulet-help = Show the unlocked amulet on your character.
ew-look-gem-help = Show the unlocked gem on your character.
ew-color-picker-help = Choose the hue and brightness here, or enter precise RGB values.
ew-input-device-help = Select which microphone is used by the proxy.
ew-output-device-help = Select where other players’ voices are played.

ew-revive-rules = Revival: throw at a marker
ew-rules-current = Current run: applied settings
ew-rules-next = Next run: pending settings
ew-rules-next-host = These edits are not applied until the current run ends.
ew-rules-wait-host = Waiting for the host to send the current run settings…
ew-rules-guest-current = These settings were applied by the host and are read-only.
ew-rules-guest-different = The host changed settings for the next run. The current run still uses the applied settings below.

ew-seed-retry = Seed or connection recovered. Close Noita and launch it again from this lobby once the host is ready.

ew-integrity-verified = Mod files: verified
ew-integrity-mismatch = Mod files: mismatch
ew-integrity-unverified = Mod files: unverified
ew-integrity-ready = Mod files verified for connected players
ew-integrity-recheck = Recheck local mod files
ew-integrity-explain = SHA-256 of shipped mod files; advisory self-reported check, not anti-cheat.

foxy-protocol-version = Incompatible network protocol. Install the same Foxy Noita Co-op build on every computer.
foxy-protocol-recovery = Session history could not be verified. Gameplay transmission has stopped.
foxy-protocol-peer = Sync with one player has stopped. You do not need to restart your game because of this.
foxy-lobby-owner = Steam shows a different host. Check the code with the original host.
foxy-lobby-unverified = Steam could not confirm the lobby roster. You can request a new join.
foxy-steam-offline = Steam is offline. We will retry when you sign in.
foxy-lobby-verifying = Verifying the original lobby, host and mod version.
foxy-route-wait = All player connections are down. Retrying automatically.
foxy-retry-lobby = Retry this lobby
foxy-protocol-waiting = Reconnecting to the host. Wait for confirmation before buying or picking up items.
foxy-map-retry = Different world. Open the matching save or start a new run together. The lobby is still open.
foxy-resync-request = Disconnect my game and request fresh state from the host
foxy-resync-wait = The old Noita window is disconnected. Pause it and wait for the host. Keep the proxy open. Recent actions are unconfirmed.
foxy-resync-relaunch = The host confirmed the run. Close the old Noita window and launch Noita from the lobby tab. Check recent purchases, gold and items.
foxy-resync-old-running = The old Noita window is still open. Close it to enable the launch button.
foxy-resync-blocked = The request for fresh host state could not start. Close the old Noita window and try again. If this persists, ask the host for the lobby code or address to rejoin.
foxy-resync-delayed = If the host confirms the run is still active and automatic recovery has stalled, check the lobby code or address. Close the old Noita window, leave the lobby and reconnect.

foxy_bundle_help = Updates
foxy_bundle_instructions = Close Noita and the proxy. Unpack a complete Foxy Noita Co-op archive into a new directory. All players need the same version. Start START-WINDOWS.exe on Windows or START-LINUX.desktop or START-LINUX.sh on Linux. The installer will check the files and back up your previous mod.
foxy_install_required = Check the game path. This folder does not contain a complete mod matching this version of Foxy Noita Co-op.
foxy_verify_mod = Checking Foxy Noita Co-op files…
foxy_enable_offer = You can enable the mod in the game. To configure it here, close Noita first. The proxy will back up two XML files, enable quant.ew and disable the mod sandbox and single-threaded loading.
foxy_enable_backup = Back up and enable
foxy_enable_skip = Configure in game
foxy_backup_location = Backup location
foxy_config_error = Could not apply settings. Check file access or enable the mod manually.
foxy_checkpoint_error = Could not save host world data. Check free space and access to the proxy save folder.
foxy_profile_error = Could not read or save your profile. The original file has been preserved.
foxy_steam_offline = Steam is unavailable. Check your Steam login or use a direct connection.
foxy_launch_error = Noita could not start. Check the game path and launch settings.
foxy_direct_info = QUIC measures the direct link to this player. Guests see these measurements for the host only. Counters restart when the connection changes.
foxy-quic-rtt = QUIC round trip (RTT)
foxy-quic-loss = QUIC packets lost / sent
foxy-quic-window = QUIC congestion window
ew-color-write = Could not save player appearance.
ew-no-microphone = Microphone unavailable. Check your input device before joining.
ew-no-output = The selected audio output is unavailable.
ew-peer-volume = Player volume
ew-refresh-devices = Refresh audio devices
ew-system-device = System default
foxy-log-unavailable = Log unavailable.
foxy-log-history = Run
foxy-log-copy = Copy text
foxy-log-tail = Showing the end of the log
foxy-clipboard-error = Could not access the clipboard.
foxy-link-heading = My connection
foxy-link-guest = Guest
foxy-link-rtt = Round trip to host (RTT)
foxy-link-worst = Highest guest RTT
foxy-link-connected = Online
foxy-link-loss = QUIC loss since connection
foxy-link-silence = Since last host message
foxy-link-unsent = My total unsent · oldest
foxy-link-flight = My total awaiting ACK
foxy-link-wait = Waiting for fresh measurements…
foxy-link-copy = Copy summary
foxy-link-private = Local measurements only. No names, IDs, IP addresses or raw log lines.
foxy-link-copied = Copied

foxy-net-heading = Foxy Noita Co-op queues
foxy-motion-limit = Position updates per second
foxy-motion-auto = Auto
foxy-motion-hint = Only affects this computer. Lower limits save bandwidth but motion may look less smooth to others. Slot changes and button transitions bypass this limit.
foxy-net-scope = Counts cover outgoing data. Acknowledgements come from the other proxy. Retries and silence do not measure packet loss.
foxy-net-no-peers = No other players connected.
foxy-net-failed = Sync error
foxy-net-recovering = Recovering
foxy-net-joining = Connecting…
foxy-net-busy = Reduced sync rate
foxy-net-ok = Connected
foxy-net-unsent = Unsent · age
foxy-net-flight = Waiting for acknowledgement
foxy-net-oldest = Oldest pending data
foxy-net-silence = Since last packet
foxy-net-retries = Retransmissions
foxy-net-merged = Snapshots merged
foxy-bytes = B
foxy-ms = ms
foxy-steam-scope = Steam separately estimates in-order packet delivery. A dash means no estimate yet.
foxy-steam-ping = Steam ping
foxy-steam-local = Local quality
foxy-steam-remote = Remote quality
foxy-steam-in = Incoming B/s
foxy-steam-out = Outgoing B/s
foxy-steam-rate = Send rate limit B/s
foxy-steam-unreliable = Pending unreliable bytes
foxy-steam-reliable = Pending reliable bytes
foxy-steam-unacked = Unacknowledged bytes
foxy-steam-wait = Waiting for incoming connection
foxy-steam-no-data = Connected, no details available.
foxy-guide-title = Before you start
foxy-guide-mode = Host mode
foxy-guide-match = Everyone needs the same Foxy Noita Co-op build.
foxy-friendly-active = Friendly fire is on
foxy-guide-share = Share the Steam lobby code or server address. Start Noita when the proxy is ready.
foxy-guide-net = If interrupted, check the Connection tab and wait for recovery before buying.
foxy-name = Player
foxy-reset = Reset
foxy-reset-help = Reset lobby settings and language. Keep paths, saved games and appearance.
foxy-lobbies-error = Could not load the lobby list.
foxy-new-code = This lobby code needs a newer version. Install the same build on all computers.
foxy-net-stopped = The networking thread stopped.
foxy-restart-error = Could not restart the proxy.
foxy-unban = Unban
foxy-kick = Kick
foxy-ban = Ban
foxy-mods = Mods
foxy-bind-error = Could not host a direct game. Check that UDP port 5123 is available.
foxy-connect-error = Could not connect. Check the host address and connectivity.
foxy-address-error = Could not resolve the address. Enter a host name or IP and optional port.
foxy-copy-error = Could not copy the code automatically. Copy it from the field below.
foxy-bridge-custom = Use the launch button here so Noita receives the local endpoint
foxy-mods-source = A player shares the names of enabled mods on request. The list is read at lobby entry and when the game connects. Mod files are checked separately.
foxy-mods-wait = Waiting for the player's reply…
foxy-mods-retry = Refresh list
foxy-mods-empty = No names received. The list is empty or the player's game profile is unavailable.
foxy-mods-timeout = No reply yet. Check the connection or try again.
ew-team-owner = Gold Is Explosive affects only the owner’s nuggets. It grants no general explosion immunity.
ew-team-no-explosive = Remove Gold Is Explosive from the perk pool
ew-team-copy = Selected perks go to the whole team. Matching levels from different players do not stack.
ew-team-recommended = Recommended
ew-team-personal = All personal
ew-team-list = Choose shared perks
ew-team-optional = World effects
ew-team-world = These change creature behaviour or blood flow. A personal perk can still affect the shared world indirectly.
ew-team-exceptions = Exclude these IDs
ew-team-banned = Removed from the perk pool
ew-team-order = No More Shuffle
ew-team-income = Greed
ew-team-keep = Gold Is Forever
ew-team-trick = Trick Greed
ew-team-blood = Trick Blood Money
ew-team-shop = Extra Item in Holy Mountain
ew-team-peace = Peace with Gods
ew-team-infinite = Unlimited Spells
ew-team-love = More Love
ew-team-hate = More Hatred
ew-team-gore = More Blood
ew-review-kick = Remove this player?
ew-review-ban = Block this player?
ew-review-expired = The player left or the confirmation expired. Select the player again.
ew-review-back = Back to lobby
ew-review-cancel = Cancel
ew-kick-info = This closes the connection. The player can rejoin if the lobby is open.
ew-ban-info = This ID cannot join this lobby until unblocked. A new direct connection may receive a different ID.

# Heart
game_mode_LocalHeartOnly = Running heart without a timer
foxy-heart-only-help = Death leaves a heart. It never turns into a ghost, even if nobody picks it up.
foxy-heart-still-timed = Stationary heart → ghost after 90 s
foxy-heart-still-only = Stationary heart without a timer
foxy-heart-lobby-timed = Heart → ghost after 90 s
foxy-heart-lobby-only = Heart without a timer
foxy-heart-current = Active now

# Signed Foxy releases
fox-updates = Updates
fox-update-explain = The launcher verifies the signed GitHub release and downloads only the components you need. Update together between runs.
fox-update-launcher = Open Foxy Noita Co-op through the bundled launcher to enable updates.
fox-update-offer = Signed release
fox-update-allow = Accept signed releases from the host in this lobby
fox-update-busy = Game running. Downloads are suspended until you quit Noita.
fox-download-ready = Update ready
fox-update-restart = Quit Noita and the proxy. The next launch activates the verified update. Start with --rollback to return to the previous version.
fox-update-check = Checking signature and version…
fox-update-current = No newer release is available on this channel.
fox-update-cancel = Cancel download
fox-update-error = The download or verification failed. Your installed version is safe. Retry to resume.
fox-update-group = Update group
fox-update-local = Check and download update
fox-update-take = Accept and download
fox-update-guests = Each guest agrees to the version and downloads files directly from GitHub. The host sends only the signed offer.
fox-update-preview = Include test releases
fox-update-full = Download the entire new release
fox-update-repair = To repair the installed mod, close Noita and the proxy and run the bundled launcher again. If the bundle itself is damaged, extract the GitHub ZIP into a new folder.
fox-update-received = Files
fox-update-metadata = Release metadata
fox-update-parts = Components
fox-update-verify = Checking files and preparing the next launch…
fox-update-retry = Retry download
