# Foxy Noita Co-op

[По-русски](README.ru.md) · [Install](docs/INSTALL_EN.md) · [Releases](https://github.com/Akseleron/foxy-noita-coop/releases) · [Changelog](docs/CHANGELOG_EN.md) · [Build from source](BUILD.md)

An independent co-op fork for Noita. Explore the same world, keep your own equipment and play with friends over Steam or a direct connection. Foxy focuses on recovery after disconnections and on keeping the game playable over a slow uplink.

**[v5.4.1-test](https://github.com/Akseleron/foxy-noita-coop/releases/tag/v5.4.1-test) is a prerelease.** Everyone should change versions between runs. Keep your previous folder until your group has tested the new one.

## Get started

| Platform | Download | Start |
| --- | --- | --- |
| Windows x64 | [Windows ZIP](https://github.com/Akseleron/foxy-noita-coop/releases/download/v5.4.1-test/Windows-Foxy-Noita-Coop-5.4.1-test.zip) | `START-WINDOWS.exe` |
| Linux x86-64 with Steam and Proton | [Linux ZIP](https://github.com/Akseleron/foxy-noita-coop/releases/download/v5.4.1-test/Linux-Foxy-Noita-Coop-5.4.1-test.zip) | `START-LINUX.sh` |

1. Close Noita and your old proxy. Extract the appropriate ZIP into its own folder outside the game.
2. **First launch also requires local runtime files.** Use a compatible previous Foxy bundle or the [pinned EW source](https://github.com/IntQuant/noita_entangled_worlds/tree/eca9772708d3986f044be5640dc1d6adef4fa8cb) as described in the [installation guide](docs/INSTALL_EN.md). Foxy verifies the files before importing them. You need your own copy of Noita.
3. Start the launcher, select the game if asked and follow the mod activation instructions. The host chooses the game rules. Others join the same lobby or direct address.

From 5.4.0-test, open **Updates**, enable **Include test releases** and choose **Check and download update**. For older Foxy EW packages, follow the manual instructions above. A host may offer a signed release. Each participant consents and downloads directly from GitHub between runs. The launcher checks the signature, file sizes and hashes, reuses unchanged components and switches on the next launch. Run the same starter with `--rollback` to cancel a pending update or return to the last verified version. [Verify a download independently](BUILD.md#verify-a-download).

## What changed

- Reliable gameplay actions and current player movement have different queueing needs. Foxy tracks delivery, retries missing actions and discards superseded movement where safe.
- During a loss of contact, the affected player is protected while interactions are paused. Controls resume after confirmation from the game host. Held action buttons must be released first.
- Personal gold pickups, purchases and wand ownership are tracked per player. Hosts can choose shared income with personal spending and configure which perks are shared.
- Rescue options include ghosts, runaway hearts, temple revival and a timed heart-to-ghost variant. Inventory restoration, markers, Cyrillic names, skin support and host controls are part of the fork.
- The HUD and proxy separate simulation FPS, round-trip times, update age and queue pressure. A slow simulation and an overloaded connection call for different fixes.

Noita still uses its usual simulation speed. Large amounts of terrain damage or a very slow connection can cause visible delays. Laboratory tests under Wine and Direct do not establish performance on native Windows and mobile Steam links. [Test scope and field checklist in Russian](docs/RELEASE_QA_RU.md).

## Credits and licensing

Based on [Noita Entangled Worlds](https://github.com/IntQuant/noita_entangled_worlds) by IntQuant and contributors. Substantially reworked by the Foxy Noita Co-op project. The upstream 1.6.8 game bridge and the `quant.ew` mod ID are retained for compatibility. This project is independent of IntQuant and Nolla Games.

See [NOTICE](NOTICE.txt), [MIT](LICENSE-MIT), [Apache 2.0](LICENSE-APACHE) and [third-party sources](reference/licenses/COMPONENTS.txt). The upstream dual-licensed code is used under MIT. Other components retain their own licenses. The public tree excludes Noita, Steam runtime libraries and the separately supplied files listed in [the dependency table](src/update/dependencies.sha256).
