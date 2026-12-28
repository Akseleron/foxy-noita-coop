#!/usr/bin/env bash
# Bootstrap on archive managers that discard executable bits.
set -euo pipefail
umask 077
bundle="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
bin="Linux-x86_64/foxy-start"
fail() {
    printf '%s\n' "$1" >&2
    if [[ " $* " == *' --gui '* ]]; then
        if command -v zenity >/dev/null; then zenity --error --no-markup --title='Foxy Noita Co-op' --text="$1" || true
        elif command -v kdialog >/dev/null; then kdialog --error "$1" --title 'Foxy Noita Co-op' || true
        elif command -v xmessage >/dev/null; then xmessage -center "$1" || true
        fi
    fi
    exit 1
}
error='Полностью распакуйте архив Foxy Noita Co-op для Linux в отдельную папку и повторите запуск.'
[[ -f "$bundle/SHA256SUMS" && ! -L "$bundle/SHA256SUMS" && ! -L "$bundle/Linux-x86_64" &&
   -f "$bundle/$bin" && ! -L "$bundle/$bin" ]] || fail "$error" "$@"
hash="$(awk -v file="$bin" 'substr($0,65)=="  "file {print substr($0,1,64)}' "$bundle/SHA256SUMS")"
[[ "$hash" =~ ^[0-9a-f]{64}$ ]] || fail "$error" "$@"
(cd -- "$bundle" && printf '%s  %s\n' "$hash" "$bin" | sha256sum --strict --check --status) || fail "$error" "$@"
if [[ ! -x "$bundle/$bin" ]]; then chmod u+x -- "$bundle/$bin"; fi
[[ -x "$bundle/$bin" ]] || fail "Этот диск запрещает запуск программ. Распакуйте архив в домашнюю папку." "$@"
exec "$bundle/$bin" "$@"
