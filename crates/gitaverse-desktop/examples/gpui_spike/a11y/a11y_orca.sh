#!/usr/bin/env bash
# Runs the spike and Orca on one private Xvfb display inside an isolated D-Bus session with its
# own AT-SPI bus (never the user's session or display). Orca's speech goes nowhere: its speech
# system is a name that does not exist, so it only logs "SPEECH OUTPUT" lines in its debug
# file, and every audio server variable points at a missing socket.
# Usage (inside `dbus-run-session --`): a11y_orca.sh <binary> <out-prefix> <spike args...>
set -u
BIN=$1; OUT=$2; shift 2
HERE=$(cd "$(dirname "$0")" && pwd)
export PULSE_SERVER=unix:/nonexistent/pulse PIPEWIRE_REMOTE=/nonexistent/pipewire
export AUDIODEV=null ALSA_CARD=null
# A private home for Openbox, Orca, GTK and driver caches.
mkdir -p "$OUT.home"
export HOME="$OUT.home" XDG_CONFIG_HOME="$OUT.home/.config" XDG_CACHE_HOME="$OUT.home/.cache" \
  XDG_DATA_HOME="$OUT.home/.local/share"
/usr/libexec/at-spi-bus-launcher --launch-immediately >/dev/null 2>&1 &
LAUNCHER=$!
sleep 1
for prop in IsEnabled ScreenReaderEnabled; do
  gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
    --method org.freedesktop.DBus.Properties.Set org.a11y.Status "$prop" "<true>" >/dev/null
done
exec 3>"$OUT.display"
Xvfb -displayfd 3 -screen 0 1920x1080x24 -nolisten tcp >/dev/null 2>&1 &
XVFB=$!
sleep 1
export DISPLAY=":$(head -1 "$OUT.display")"
# A window manager, so the app window gets focus and Orca sees window activation.
openbox --sm-disable >/dev/null 2>&1 &
WM=$!
sleep 1
mkdir -p "$OUT.orca-prefs"
orca -u "$OUT.orca-prefs" --speech-system no-such-speech-system --debug-file "$OUT.orca.log" >/dev/null 2>&1 &
ORCA=$!
sleep 4
"$BIN" "$@" --dump-a11y "$OUT.gpui.json" >"$OUT.app.out" 2>"$OUT.app.err" &
APP=$!
sleep "${A11Y_WAIT:-14}"
python3 -I "$HERE/atspi_dump.py" "${A11Y_DEPTH:-12}" "${A11Y_CHILDREN:-80}" >"$OUT.atspi.txt" 2>&1
wait $APP
sleep 1
kill $ORCA $WM $XVFB $LAUNCHER 2>/dev/null
echo "done display=$DISPLAY"
