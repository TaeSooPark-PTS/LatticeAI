#!/usr/bin/env bash
set -euo pipefail

/usr/libexec/at-spi-bus-launcher --launch-immediately &
sleep 2
for property in IsEnabled ScreenReaderEnabled; do
  dbus-send --session --print-reply --dest=org.a11y.Bus /org/a11y/bus \
    org.freedesktop.DBus.Properties.Set string:org.a11y.Status "string:$property" variant:boolean:true
done
"$1" &
/usr/bin/python3 "$(dirname "$0")/read_window_linux.py" $!
