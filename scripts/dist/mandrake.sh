#!/bin/sh
# Launches mandrake-launcher when invoked with no arguments; passes arguments through to mandrake.
here="$(cd "$(dirname "$0")" && pwd)"
conf="${XDG_CONFIG_HOME:-$HOME/.config}/mandrake"
mkdir -p "$conf" 2>/dev/null || true
for f in mandrake.original.toml mandrake.modernretro.toml; do
    [ -e "$here/$f" ] && [ ! -e "$conf/$f" ] && cp "$here/$f" "$conf/$f" 2>/dev/null || true
done
cd "$here" || exit 1
if [ "$#" -eq 0 ] && [ -x "$here/mandrake-launcher" ]; then
    exec "$here/mandrake-launcher"
fi
exec "$here/mandrake" "$@"
