# Release notes

## 5.4.4-test · Hearts and reconnects

- The host waits for current player states before ending a run on reconnect. The proxy retains a history of full host checkpoints.
- Fixed restored heart detection, handling of expired timers when terrain loads again, and repeat revivals at the final altar after healing.
- The spectator camera, audio listener and shield follow the selected player. Residual audio still needs testing.

Update everyone between runs. Dragon rewards retain the 5.4.3-test behavior. Physical Windows, Steam and LTE testing remains open.

## 5.4.3-test · Returning to play

- The host can see each player's death state and why recovery is blocked. Emergency recovery asks for confirmation and checks the selected player's current form again.
- Saved hearts can contain different line endings after loading a game. The timed ghost now accepts both formats for its wand records. Corrupt records leave the heart available.
- A delayed carrier inventory should no longer capture a player after revival. Item recovery still stops when the original items cannot be accounted for.
- Reconnecting clients check the host reply and position freshness. Congested connections can still delay actions.
- The new personal dragon reward path still needs an in-game test.

Update the whole party between runs. Keep your previous installation and back up your run.

## 5.4.2-test · Gold, duplicate delivery and updates

- Gold events can use the existing connection when a damage callback runs during entity synchronisation. This fixes a case where remote players missed drops.
- Replaying a distant enemy death when a player returns no longer creates a second reward. Ordinary local drops and death effects still run.
- Direct connections now reject the incompatible 5.4.0 game before world transfer. Everyone needs 5.4.2. A host may keep waiting if an old guest does not respond.
- The proxy promptly acknowledges a duplicate action even when sending an ordinary message in the same direction. The gameplay action is applied once.
- The release check accepts compressed GitHub API responses. The update panel and installation guide explain how to repair damaged files.
- The package version is 5.4.2. The game is 5.4.2. The starter remains at 5.4.0. Everyone must update together. Keep the original folder and update from 5.4.0-test between runs.
- Gameplay and action ordering are unchanged. Under severe packet loss, shots may still be delayed by several seconds.

## 5.4.0-test · First GitHub prerelease

**Install this version manually once.** [Windows and Linux instructions](https://github.com/Akseleron/foxy-noita-coop/blob/v5.4.0-test/docs/INSTALL_EN.md) explain the separate runtime requirement, migration and rollback. Close Noita and your old proxy first. Use a fresh folder and update together between runs. Keep the old kit.

### Launcher and updates

- The application is now called **Foxy Noita Co-op**. The game still uses `quant.ew` and the 1.6.8 bridge. The start menu links to this project.
- Windows x64 and Linux x86-64 launchers check the local mod and save the old mod folder before switching. Linux uses your selected Proton prefix to find the corresponding mod settings.
- A single update action checks GitHub Releases. Stable and test channels are separate. A host can offer a specific signed release, with approval on each guest. Game and launcher versions can change separately.
- A signed catalogue authenticates platform indexes and complete archives. The updater verifies local files, fetches changed components, uses a binary patch when the exact base matches, and resumes a partial transfer when the server supports it. The original shortcut verifies and starts the new launcher after exit.
- The initial package omits third-party runtime files supplied separately by the player. A first installation checks 167 mod files and the platform Steam library locally. It never needs a GitHub access token.

### Gameplay and recovery

- The proxies check the network revision before sharing a world. Builds through 5.3 use the previous update format and a different network revision. Switch the whole group to 5.4 before joining.

- Fixed a missing Lua helper used by biome generation and ghost behavior after removing an unused library.
- Improved the first direct connection so a peer can receive a version rejection before the socket closes. Old protocols must update to join.
- The fork tracks individual equipment, inventory snapshots and shop transactions. The host chooses how rewards and perks are shared. Explosive Gold and its protection stay with the owner under the default rules.
- Ghost and heart rescue modes, temple markers, spectator inventory, skins, Cyrillic names, host controls and connection diagnostics carry over from earlier private builds.
- During recovery, gameplay interactions remain blocked until the expected game host confirms the run. Release held actions before pressing them again. A slow but progressing queue should not trigger the same timeout as a dead link.

### Limits

This is a test release. Terrain-heavy casts and severe bandwidth limits still delay synchronization. Simulation speed and physics are unchanged. The field checklist includes separate PCs, native Windows hosting and real Steam relays over intermittent mobile access.
