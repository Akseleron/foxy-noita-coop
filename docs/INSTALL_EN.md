# Foxy Noita Co-op 5.4.1-test

[GitHub Releases · v5.4.1-test](https://github.com/Akseleron/foxy-noita-coop/releases/tag/v5.4.1-test) · [Windows x64 ZIP](https://github.com/Akseleron/foxy-noita-coop/releases/download/v5.4.1-test/Windows-Foxy-Noita-Coop-5.4.1-test.zip) · [Linux x86_64 ZIP](https://github.com/Akseleron/foxy-noita-coop/releases/download/v5.4.1-test/Linux-Foxy-Noita-Coop-5.4.1-test.zip)

**Prerelease.** Update between runs. From 5.4.0-test, open **Updates**, enable **Include test releases** and select **Check and download update**. Once the download is ready, close the proxy and run the same starter again. For a first installation or a move from the older Foxy EW, follow the ZIP instructions below.

## What to download

1. Download the Foxy ZIP for your operating system above. Compare its SHA-256 with the digest for that exact file on the release page. Commands are below.
2. **Some files are licensed separately.** If you already have a compatible extracted Foxy EW bundle for the same OS, keep it beside the new folder. A copy of the old mod in Noita alone may lack the required Steam library.
3. **First installation without an older bundle?** Use a legally obtained copy of [Entangled Worlds 1.6.8 at this revision](https://github.com/IntQuant/noita_entangled_worlds/tree/eca9772708d3986f044be5640dc1d6adef4fa8cb) or the [source ZIP for that revision](https://github.com/IntQuant/noita_entangled_worlds/archive/eca9772708d3986f044be5640dc1d6adef4fa8cb.zip) under its authors’ terms. Extract everything, including hidden files. Put the `noita_entangled_worlds-eca9772708d3986f044be5640dc1d6adef4fa8cb` folder beside the extracted Foxy folder. It should contain both `quant.ew` and `redist` directly.

A fresh installation needs both the Foxy ZIP and these local dependencies. The launcher imports files from disk. It checks the SHA-256 of **167 mod files and one Steam library** for your OS against `DEPENDENCIES.sha256`. Installation stops if it cannot find a complete matching set. Keep the source files for reinstalling. You do not need to run an older proxy.

## First launch

Close Noita and your previous proxy. If you have never played Noita, run it once from Steam and quit. Wait for Steam Cloud to sync. Back up your previous bundle, proxy profile, original skins, `save00` and `save_shared`. Extract the complete Foxy ZIP to a new writable folder **outside Noita**. Open Steam. The launcher selects the game automatically if it finds one copy. To choose another, use `--game-path`.

| | Windows x64 | Linux x86_64 with Proton |
|---|---|---|
| Save location | `%USERPROFILE%\AppData\LocalLow\Nolla_Games_Noita` | In the game library under `steamapps/compatdata/881100/pfx/drive_c`, find `AppData/LocalLow/Nolla_Games_Noita` in the Steam user profile |
| Start | Run **START-WINDOWS.exe** in the extracted folder | Open **START-LINUX.desktop** or run `bash ./START-LINUX.sh --gui` inside the extracted folder |
| If asked for the game | Select `noita.exe` | Select the folder containing `noita.exe` and `data/data.wak` |
| If asked for dependencies | Select your **previous** `START-WINDOWS.exe` or `redist\steam_api64.dll` in the extracted EW revision | Select the previous Linux bundle folder or the folder containing both `quant.ew` and `redist` |

Linux needs a filesystem that allows execution, a graphical session, Bash, `awk`, `sha256sum`, glibc 2.31 or newer, `libasound.so.2`, `libopus.so.0`, `libgcc_s.so.1`, Proton and the matching Steam Linux Runtime. For folder dialogs install Zenity or KDialog, or specify both paths in the terminal as shown below.

The proxy opens after installation. Choose your language and check the save path shown. **Back up and enable** backs up the XML files it changes in `foxy-ew-backups` in your proxy profile, enables `quant.ew` and disables the mod sandbox and single-threaded loading in Noita. Use only mods you trust. If the path is wrong or you prefer manual setup, select **Configure in game** and apply those settings yourself.

## Join a game

- The host sets the rules, selects **Create lobby** and shares the code. Guests use **Connect to lobby in clipboard** or **Join by code**. For direct IP play use **Create a server** and **Connect to IP**. The host needs a reachable UDP port, by default 5123.
- Check the versions, player list and file status. Each player selects **Start noita** from their own lobby. Begin a fresh run when switching to 5.4.1. To continue a run made on this version, resume the same run in both the proxy and Noita. Starting a new run resets the proxy’s run state.
- A fresh profile uses instant ghosts on death. For revivals with a timer and shared income, the host selects **Running heart → ghost after 90 s** and enables **Shared income, personal spending**. Shared income is off in a fresh profile. When enabled, each nugget pickup pays everyone the full amount. Only the buyer pays for a purchase.
- Personal shops and map-spawned wands are on by default outside PvP. Dropped items are shared. The host chooses team perks under **Perks → Shared perks**. Greed, No More Shuffle and Gold Is Forever are shared by default. Gold Is Explosive is personal. With shared income, it affects only the owner’s nuggets. It grants no general explosion immunity.
- In the timed mode, catch the heart within 90 seconds and throw it at a plus sign. Carrying stops the timer and dropping starts a fresh 90 seconds. If the heart turns into a ghost, defeat it. A revival spot left by a personal health pickup is single-use. The altar in the Holy Mountain can be reused.
- With personal HP, collect healing and max HP hearts where they spawn. One player can collect an orb for the team. Each player gets a reward nearby, even far away. Depending on individual unlock history, an ordinary orb can give a spell card or extra health.
- Outside PvP and permanent death, the host has in-game tools above the quick slots to teleport players, restore camera control and request an item sync. Check the destination for hazards. The host can kick or block a player in the current lobby using the proxy. If names match, check the ID and connection status first.

## Profiles, skins and updates

- When replacing a mod, the launcher keeps the old folder at `Noita/.foxy-ew-backups/<timestamp>/quant.ew`. Keep your skin mod installed separately or through Steam Workshop and enable it in Noita. Leave the generated `files/system/player/tmp` cache behind. Never mix files from different bundles.
- A fresh extraction gets its own `Windows-x64/profile` or `Linux-x86_64/profile`. To transfer settings only, copy your old `proxy.ron` into that profile before the first launch and review the settings. Alternatively pass `--proxy-data-path` on every launch with the path to a **working copy of a folder** containing `proxy.ron`. The proxy writes to this copy. Keep the original safe. If the file cannot be read, the proxy warns you and uses defaults. Leave the old `save_state` out of a new run.
- For future updates, everyone should quit Noita and turn off automatic game launch. Outside a lobby, choose **Updates → Check and download update**. In the lobby the host can select **Update group**. Keep **Include test releases** enabled while only the test channel is available.
- Once the host has verified the signed update, guests can choose **Accept and download** or give consent for that lobby in advance. Each player downloads files for their own OS from GitHub. If interrupted, select **Retry download**. To download an entire **newer** release, select **Download the full ZIP for recovery**. With no newer release available the button only checks the channel.
- If the installed mod is damaged, close Noita and the proxy. Run the same launcher from the intact extracted bundle. It checks the mod and can reinstall it from local files, leaving the previous folder and user additions in `Noita/.foxy-ew-backups`. If the bundle itself is damaged, extract the GitHub ZIP into a separate folder and retain your previous profile.
- Wait for the ready message, close the proxy and run **the same launcher** to switch to the verified update with your existing profile. Keep the original bundle and `.foxy-updates` in place. Compare versions before playing again.

## Slowdowns and disconnects

- In the game's diagnostics, FPS measures game speed and RTT measures round-trip delay. Check frame time, position age and gaps between updates. A dash means no recent measurement. The proxy's connection panel shows network RTT to the host, or the largest RTT to any guest if you are hosting.
- For limited upload bandwidth, start with **Position updates per second** on Auto, then try 20 or 10. A lower cap makes movement look less frequent to other players. During heavy firing the optional lighter effects setting reduces some cosmetic effects locally below 50 FPS.
- During recovery, wait for the host and avoid repeating purchases. Controls and pickups may pause. Your character keeps its body and inventory while physics, existing projectiles and companions continue. If prompted, release the left mouse button and press it again.
- If asked to close the old Noita window, leave the proxy in the lobby, close only that game window and wait for **Start noita**. Do not end the run to reconnect.
- For troubleshooting, note the time, actions and wand build. Save `ew_log.txt` from both sides in the active version's platform folder, under `.foxy-updates` after a managed update. Remove private paths, addresses and IDs before sharing.

## File checks and explicit paths

Run the first command in your downloads folder. Run the other two separately in the extracted Foxy folder. Replace the sample paths. The third command **installs the mod and opens the proxy**.

```powershell
Get-FileHash .\Windows-Foxy-Noita-Coop-5.4.1-test.zip -Algorithm SHA256
(Start-Process -FilePath '.\START-WINDOWS.exe' -ArgumentList '--verify-only' -PassThru -Wait).ExitCode
.\START-WINDOWS.exe --game-path "..\Noita" --runtime-dir "..\EW-1.6.8"
```

```bash
sha256sum Linux-Foxy-Noita-Coop-5.4.1-test.zip
bash ./START-LINUX.sh --verify-only
bash ./START-LINUX.sh --game-path "/path/to/Noita" --runtime-dir "/path/to/EW-1.6.8"
```

- Exit code 0 from `--verify-only` means the selected bundle passed its `SHA256SUMS` checks. It does not confirm that the game and all external dependencies are present. `--no-launch` installs the mod and stops before starting Steam or the proxy. `--no-steam-start` only disables automatic Steam startup.
- `--runtime-dir` adds a search folder. Point it at an extracted bundle or the parent folder of `quant.ew` and `redist`. ZIP, DLL and EXE files are invalid for this option. You can also put both subfolders directly under `Dependencies` beside the launcher. Avoid copying individual files into the proxy or mod.
- For a custom Proton prefix, set `FOXY_EW_COMPAT_DIR` to the absolute path of the folder containing `config_info` and `pfx`. Always verify the XML path shown by the proxy. If it points to another profile, configure the mod in game.

## Going back

**After a managed update**, close Noita and the proxy. Run `.\START-WINDOWS.exe --rollback` or `bash ./START-LINUX.sh --rollback` with the same path options as before. This first cancels a prepared update awaiting activation. If none is pending, the launcher installs the previous verified version or the original bundle. A fresh 5.4.1-test installation has no earlier version. This command does not restore settings or saves.

**To return to older Foxy EW**, close both programs, move `Noita/mods/quant.ew` outside `mods` and restore the whole previous folder from `Noita/.foxy-ew-backups`. If there was no previous mod, leave it out. If necessary, restore `save00/mod_config.xml` and `save_shared/config.xml` from the settings backup after preserving newer edits. Start the older bundle with its own profile. The new launcher will reinstall its version next time you run it.

See `CHANGELOG-EN.md` for changes, `QA-RU.md` for test coverage and limitations in Russian, and `Licenses` for license texts.
