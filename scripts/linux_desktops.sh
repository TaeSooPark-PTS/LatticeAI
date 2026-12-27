#!/usr/bin/env bash
set -euo pipefail

DESKTOP="${1:?x11, sway, gnome or keyring}"
cd "$(dirname "$0")/../rust"

export NO_AT_BRIDGE=0 GTK_MODULES='' LC_ALL=C.UTF-8 GDK_SCALE=1
CARGO_TEST=(cargo test -q -p lattice-desktop-linux)
CHILDREN=()

finish() {
  for child in "${CHILDREN[@]}"; do kill "$child" 2>/dev/null || true; done
}
trap finish EXIT

begin() {
  local log="${RUNNER_TEMP:-/tmp}/$1.log"
  shift
  "$@" >"$log" 2>&1 &
  CHILDREN+=("$!")
}

until_there() {
  for _ in $(seq 100); do
    if "$@" >/dev/null 2>&1; then return; fi
    sleep 0.1
  done
  echo "never came: $*" >&2
  tail -n 40 "${RUNNER_TEMP:-/tmp}"/*.log >&2
  exit 1
}

with_openbox() {
  local up
  up="$(mktemp -u)"
  # WHY: openbox names itself early and loses windows that open before its start has ended.
  DISPLAY="$1" begin "$2" openbox --startup "touch $up"
  until_there test -e "$up"
  rm -f "$up"
}

x11() {
  export XDG_SESSION_TYPE=x11
  # WHY: without -noreset the server starts over when xdpyinfo leaves, and can turn openbox away.
  begin xvfb Xvfb :90 -screen 0 3840x2160x24 -nolisten tcp -noreset
  until_there xdpyinfo -display :90
  with_openbox :90 openbox
  echo "== an X server with one 4K monitor"
  DISPLAY=:90 "${CARGO_TEST[@]}" --test probe -- --ignored --exact in_x11 --nocapture
  DISPLAY=:90 "${CARGO_TEST[@]}" --test clipboard -- --ignored --exact \
    copies_on_an_x_server_are_read_and_marked_ones_are_not
  DISPLAY=:90 "${CARGO_TEST[@]}" --test live -- --ignored --nocapture --test-threads 1 \
    --skip a_real_device_is_told_from_a_program \
    --skip the_stop_shortcut_of_a_real_keyboard_ends_a_drag_and_lets_go

  echo "== a desktop whose devices belong to another server"
  begin outer Xvfb :91 -screen 0 1920x1080x24 -nolisten tcp -noreset
  until_there xdpyinfo -display :91
  DISPLAY=:91 begin inner Xephyr :92 -screen 1920x1080 -no-host-grab -noreset
  until_there xdpyinfo -display :92
  with_openbox :92 openbox-inner
  DISPLAY=:92 LATTICE_OUTER_DISPLAY=:91 "${CARGO_TEST[@]}" --test live -- --ignored --nocapture \
    --test-threads 1 a_real_device_is_told the_stop_shortcut_of_a_real_keyboard
}

wayland_place() {
  XDG_RUNTIME_DIR="$(mktemp -d)"
  export XDG_RUNTIME_DIR XDG_SESSION_TYPE=wayland
  chmod 700 "$XDG_RUNTIME_DIR"
  unset DISPLAY
}

sway_desktop() {
  wayland_place
  export XDG_CURRENT_DESKTOP=sway WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 \
    WLR_RENDERER=pixman
  begin sway sway --config /dev/null
  until_there compgen -G "$XDG_RUNTIME_DIR/wayland-?"
  WAYLAND_DISPLAY="$(basename "$(compgen -G "$XDG_RUNTIME_DIR/wayland-?" | head -n 1)")"
  export WAYLAND_DISPLAY
  dbus-update-activation-environment --all
  "${CARGO_TEST[@]}" --test probe -- --ignored --exact in_sway --nocapture
  "${CARGO_TEST[@]}" --test clipboard -- --ignored --exact \
    copies_on_a_compositor_are_read_and_marked_ones_are_not
}

gnome() {
  wayland_place
  export XDG_CURRENT_DESKTOP=GNOME XDG_DATA_HOME="$XDG_RUNTIME_DIR/data" \
    XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/config"
  mkdir -p "$XDG_DATA_HOME" "$XDG_CONFIG_HOME/xdg-desktop-portal"
  # WHY: the test itself answers for the shortcuts, which this GNOME cannot offer yet.
  printf '[preferred]\ndefault=gnome;gtk;\norg.freedesktop.impl.portal.GlobalShortcuts=lattice\n' \
    >"$XDG_CONFIG_HOME/xdg-desktop-portal/gnome-portals.conf"
  begin pipewire pipewire
  begin wireplumber wireplumber
  begin shell gnome-shell --headless --unsafe-mode --wayland-display=lattice-0 \
    --virtual-monitor 1600x1000
  until_there test -S "$XDG_RUNTIME_DIR/lattice-0"
  export WAYLAND_DISPLAY=lattice-0
  dbus-update-activation-environment --all
  gsettings set org.gnome.desktop.interface toolkit-accessibility true
  until_there gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell \
    --method org.gnome.Shell.Eval 0
  "${CARGO_TEST[@]}" --test probe -- --ignored --exact in_gnome --nocapture
  "${CARGO_TEST[@]}" --test wayland -- --ignored --nocapture --test-threads 1
}

keyring() {
  XDG_DATA_HOME="$(mktemp -d)"
  export XDG_DATA_HOME
  printf 'only for this test' | gnome-keyring-daemon --unlock --components=secrets --daemonize
  cargo test -q -p lattice-vault --lib -- --ignored --exact --nocapture \
    device::linux::tests::a_real_keyring_shares_its_keys_with_other_programs
}

case "$DESKTOP" in
  x11) x11 ;;
  sway) sway_desktop ;;
  gnome) gnome ;;
  keyring) keyring ;;
  *) echo "unknown desktop: $DESKTOP" >&2; exit 2 ;;
esac
