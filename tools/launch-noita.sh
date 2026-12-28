#!/usr/bin/env bash
# Called by the proxy. Use the prefix belonging to this Noita library.
set -euo pipefail
umask 077
case "${1-}" in
  -h|--help)
    printf '%s\n' 'Foxy Noita Co-op Proton launcher. Set FOXY_EW_GAME_PATH and NP_NOITA_ADDR.' \
      '--check    resolve and display paths without running Proton, Steam or Noita'
    exit 0;;
  --check|'') ;;
  *) printf '%s\n' 'Unexpected argument. Use --help.' >&2; exit 2;;
esac
check=0
[[ "${1-}" != --check ]] || check=1
fail() {
    printf 'Foxy Noita Co-op: %s\n' "$*" >&2
    if [[ "${FOXY_EW_GUI:-0}" == 1 && "$check" == 0 ]]; then
        if command -v zenity >/dev/null; then zenity --error --no-markup --title='Foxy Noita Co-op' --text="$*" || true
        elif command -v kdialog >/dev/null; then kdialog --error "$*" --title 'Foxy Noita Co-op' || true
        elif command -v xmessage >/dev/null; then xmessage -center "$*" || true
        fi
    fi
    exit 1
}
game="${FOXY_EW_GAME_PATH:-$PWD}"
[[ -f "$game/noita.exe" && -f "$game/data/data.wak" ]] || fail 'Выберите папку Noita с noita.exe и data/data.wak.'
game="$(realpath -e -- "$game")"
exe="$game/noita.exe"
compat="${FOXY_EW_COMPAT_DIR:-$(dirname -- "$(dirname -- "$game")")/compatdata/881100}"
[[ "$compat" == /* ]] || fail 'FOXY_EW_COMPAT_DIR должен быть абсолютным путём к префиксу Proton.'
[[ -f "$compat/config_info" && -d "$compat/pfx" ]] || fail 'Нет готового профиля Proton для этой копии Noita. Проверьте библиотеку и первый запуск в Steam.'
compat="$(realpath -e -- "$compat")"
steam=''
for candidate in "${STEAM_COMPAT_CLIENT_INSTALL_PATH:-}" "${XDG_DATA_HOME:-$HOME/.local/share}/Steam" \
                 "$HOME/.steam/steam" "$HOME/.var/app/com.valvesoftware.Steam/data/Steam"; do
    if [[ -n "$candidate" && -d "$candidate/steamapps" ]]; then
        steam="$(realpath -e -- "$candidate")"
        break
    fi
done
[[ -n "$steam" ]] || fail 'Не найдена папка Steam. Проверьте STEAM_COMPAT_CLIENT_INSTALL_PATH.'
fonts="$(sed -n '2{s/\r$//;p;q;}' "$compat/config_info")"
[[ "$fonts" == /* ]] || fail 'В профиле игры не указан абсолютный путь к шрифтам Proton.'
proton_dir="$(dirname -- "$(dirname -- "$(dirname -- "$fonts")")")"
proton="$proton_dir/proton"
[[ -f "$proton" && -x "$proton" ]] || fail "Не найден Proton из профиля этой игры. Проверьте совместимость Noita в Steam. $proton"
command=("$proton" run "$exe")
runtime_id=''
if [[ -f "$proton_dir/toolmanifest.vdf" ]]; then
    runtime_id="$(sed -nE 's/^[[:space:]]*"require_tool_appid"[[:space:]]+"([0-9]+)".*/\1/p' "$proton_dir/toolmanifest.vdf")"
fi
if [[ -n "$runtime_id" && "$runtime_id" != 0 ]]; then
    [[ "$runtime_id" =~ ^[0-9]+$ ]] || fail 'Несколько несовместимых требований Steam Linux Runtime.'
    libs=("$(dirname -- "$(dirname -- "$game")")" "$(dirname -- "$(dirname -- "$proton_dir")")" "$steam/steamapps")
    if [[ -f "$steam/steamapps/libraryfolders.vdf" ]]; then
        while IFS= read -r lib; do
            [[ "$lib" != /* ]] || libs+=("$lib/steamapps")
        done < <(sed -nE 's/^[[:space:]]*"path"[[:space:]]+"([^"]+)".*/\1/p' "$steam/steamapps/libraryfolders.vdf")
    fi
    runtime=''
    for lib in "${libs[@]}"; do
        acf="$lib/appmanifest_$runtime_id.acf"
        folder=''
        if [[ -f "$acf" ]]; then
            folder="$(sed -nE 's/^[[:space:]]*"installdir"[[:space:]]+"([^"]+)".*/\1/p' "$acf")"
        elif [[ "$runtime_id" == 1628350 ]]; then folder='SteamLinuxRuntime_sniper'; fi
        [[ -n "$folder" && "$folder" != */* && "$folder" != *$'\n'* && "$folder" != '.' && "$folder" != '..' ]] || continue
        if [[ -x "$lib/common/$folder/_v2-entry-point" ]]; then
            runtime="$lib/common/$folder/_v2-entry-point"
            break
        fi
    done
    [[ -n "$runtime" ]] || fail "Не найден Steam Linux Runtime $runtime_id, необходимый для выбранного Proton."
    command=("$runtime" --verb=run "${command[@]}")
fi
# The proxy serializes SocketAddr, so only canonical numeric addresses
# reach this launcher. Never infer a different session from invalid input.
valid_bridge() {
    local addr="$1" host port i
    host="${addr%:*}"
    port="${addr##*:}"
    [[ "$port" =~ ^[1-9][0-9]{0,4}$ ]] && (( 10#$port <= 65535 )) || return 1
    [[ "$host" != '[::1]' ]] || return 0
    [[ "$host" =~ ^127\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$ ]] || return 1
    for i in "${BASH_REMATCH[@]:1}"; do
        [[ "$i" == 0 || "$i" != 0* ]] && (( 10#$i <= 255 )) || return 1
    done
    return 0
}
addr="${NP_NOITA_ADDR-127.0.0.1:21251}"
valid_bridge "$addr" || fail 'Прокси не сообщил корректный локальный адрес Noita.'
if (( check )); then
    printf 'Steam %s\nPrefix %s\nAddress %s\n' "$steam" "$compat" "$addr"
    printf 'Command'
    printf ' %q' "${command[@]}"
    printf '\n'
    exit 0
fi
cd -- "$game"
export STEAM_COMPAT_CLIENT_INSTALL_PATH="$steam" STEAM_COMPAT_DATA_PATH="$compat"
export SteamAppId=881100 SteamGameId=881100 NP_NOITA_ADDR="$addr"
exec "${command[@]}"
