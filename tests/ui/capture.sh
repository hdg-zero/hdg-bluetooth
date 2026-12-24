#!/usr/bin/env bash
# Photographie l'interface dans un compositeur sans écran, avec l'agent factice.
#
#   tests/ui/capture.sh DOSSIER [SCÈNE[:TOUCHES]...]
#
# TOUCHES : suite de touches pour wtype, séparées par des virgules (Tab,Return). Demande sway, grim, wtype et quickshell.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
out="${1:?dossier de sortie}"
shift
[ $# -gt 0 ] || set -- base scan off stopped empty confirm show pin file transfer base:Tab,Tab,Tab,Tab,Return
mkdir -p "$out"

export XDG_RUNTIME_DIR; XDG_RUNTIME_DIR="$(mktemp -d)"
export WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1
export LIBGL_ALWAYS_SOFTWARE=1 QT_QUICK_BACKEND="${QT_QUICK_BACKEND:-}"
trap 'kill $(jobs -p) 2>/dev/null || true; rm -rf "$XDG_RUNTIME_DIR"' EXIT

cat >"$XDG_RUNTIME_DIR/sway" <<CONF
output HEADLESS-1 resolution 1080x1520 scale 2
output HEADLESS-1 background #1c2733 solid_color
default_border none
for_window [app_id="hdg-bluetooth"] floating enable, resize set 440 680, move position 50 40
CONF
sway -c "$XDG_RUNTIME_DIR/sway" >"$out/sway.log" 2>&1 &
for _ in $(seq 100); do
    WAYLAND_DISPLAY="$(cd "$XDG_RUNTIME_DIR" && find . -maxdepth 1 -name "wayland-?" -printf "%f" -quit)"
    [ -n "$WAYLAND_DISPLAY" ] && break
    sleep 0.1
done
export WAYLAND_DISPLAY

for shot in "$@"; do
    scene="${shot%%:*}" keys="${shot#"$scene"}" keys="${keys#:}"
    "$here/demo_agent.py" "$scene" & agent=$!
    sleep 0.3
    LC_ALL=fr_FR.UTF-8 quickshell --path "$here/../../ui" >"$out/$scene.log" 2>&1 & ui=$!
    sleep "${SETTLE:-4}"
    name="$scene"
    if [ -n "$keys" ]; then
        name="$scene-detail"
        IFS=, read -ra list <<<"$keys"
        # Un seul appel : chaque lancement de wtype crée un clavier, dont le départ retire le focus.
        arguments=(-s 300)
        for key in "${list[@]}"; do arguments+=(-k "$key" -s 150); done
        arguments+=(-s 1500)
        wtype "${arguments[@]}" & typing=$!
        sleep "$(awk "BEGIN { print 1.4 + ${#list[@]} * 0.15 }")"
    fi
    grim -g "${AREA:-50,40 440x680}" "$out/$name.png"
    [ -z "$keys" ] || wait "$typing"
    kill "$ui" "$agent"
    wait "$ui" "$agent" 2>/dev/null || true
done
