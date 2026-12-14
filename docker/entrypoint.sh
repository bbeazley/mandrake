#!/bin/bash
set -u
conf() { if [ -f "/config/$1" ]; then echo "/config/$1"; else echo "/etc/myth2/$1"; fi; }
SERVER_CONF=$(conf server.toml)
PROXY_CONF=$(conf proxy.toml)
if [ "${M2_SITE_DATA:-0}" = 1 ] && ! [ -f /config/proxy.toml ]; then
  PROXY_CONF=/etc/myth2/proxy-site.toml
  echo "myth2-entrypoint: M2_SITE_DATA=1: /data/myth2/tags and /data/plugins are served to browsers"
fi
if ! [ -d /data/myth2/tags ]; then
  echo "myth2-entrypoint: no /data/myth2/tags: mount the Myth II folder there (MYTH2_DATA)" >&2
  exit 2
fi
if [ "${M2_SITE_M3_MAPS:-0}" = 1 ]; then
  if [ ! -d /data/m3_maps ] || ! find -L /data/m3_maps -maxdepth 1 -type f -iname '*.tag' | grep -q .; then
    echo "myth2-entrypoint: M2_SITE_M3_MAPS=1 but no .tag files in /data/m3_maps (mount M3_MAPS_DATA)" >&2
    exit 2
  fi
  if ! [ -f /config/server.toml ]; then
    {
      echo 'experimental_m3_maps = true'
      echo 'm3_maps_dir = "/data/m3_maps"'
      sed 's/^map = "85gi"/map = "10ph"/' "$SERVER_CONF"
    } >/tmp/server.toml
    SERVER_CONF=/tmp/server.toml
  fi
  echo "myth2-entrypoint: M2_SITE_M3_MAPS=1: Myth III maps in Myth II enabled from /data/m3_maps (default map 10ph)"
fi
if ! [ -w /films ]; then
  echo "myth2-entrypoint: /films is not writable by uid $(id -u) (mkdir it on the host, owned by that uid)" >&2
  exit 2
fi
LOGS=/logs
if ! [ -w "$LOGS" ]; then
  echo "myth2-entrypoint: $LOGS is not writable by uid $(id -u); logging to stdout only" >&2
  LOGS=""
fi
log() { if [ -n "$LOGS" ]; then tee -a "$LOGS/$1.log"; else cat; fi; }
TFL_CONF=""
if [ -d /data/tfl/tags ]; then
  TFL_CONF=$(conf tfl-server.toml)
  echo "myth2-entrypoint: TFL: mandrake-server $TFL_CONF ${M2_TFL_SERVER_ARGS:-}"
else
  echo "myth2-entrypoint: no /data/tfl/tags: no TFL instance (mount TFL's folder there, TFL_DATA)"
fi

if ! [ -f /config/proxy.toml ] && { [ -n "$TFL_CONF" ] || [ "${M2_SITE_M3_MAPS:-0}" = 1 ]; }; then
  {
    cat "$PROXY_CONF"
    if [ "${M2_SITE_M3_MAPS:-0}" = 1 ]; then
      echo 'experimental_m3_maps = true'
      echo 'm3_maps_dir = "/data/m3_maps"'
      echo 'serve_m3_maps = true'
      echo "myth2-entrypoint: M2_SITE_M3_MAPS=1: /data/m3_maps is served to browsers under /game/m3_maps/" >&2
    fi
    if [ -n "$TFL_CONF" ] && [ "${M2_SITE_TFL:-0}" = 1 ]; then
      echo 'tfl_dir = "/data/tfl"'
      echo "myth2-entrypoint: M2_SITE_TFL=1: /data/tfl/tags is served to browsers" >&2
    fi
    if [ -n "$TFL_CONF" ]; then
      printf '[targets]\ntfl = "127.0.0.1:3454"\n'
    fi
  } >/tmp/proxy.toml
  PROXY_CONF=/tmp/proxy.toml
  if [ -n "$TFL_CONF" ]; then
    echo "myth2-entrypoint: TFL: the proxy's /myth2-ws/tfl reaches the TFL instance"
  fi
fi
if [ "${M2_ROOMS_ENABLED:-0}" = 1 ]; then
  if ! [ -f /config/server.toml ]; then
    {
      cat "$SERVER_CONF"
      echo ""
      echo "[rooms]"
      echo "enabled = true"
      echo "max_rooms = ${M2_ROOMS_MAX:-8}"
      echo "port_start = ${M2_ROOMS_PORT_START:-3460}"
      echo "port_end = ${M2_ROOMS_PORT_END:-3467}"
      echo 'control_bind = "127.0.0.1:3452"'
      echo "idle_timeout_secs = ${M2_ROOMS_IDLE_TIMEOUT_SECS:-120}"
      echo "empty_reap_secs = ${M2_ROOMS_EMPTY_REAP_SECS:-30}"
      echo "create_rate_limit_per_ip = ${M2_ROOMS_RATE_LIMIT:-5}"
      _public_host="${M2_PUBLIC_HOST:-}"
      if [ -n "${_public_host//[[:space:]]/}" ]; then
        _esc_host=${_public_host//\\/\\\\}
        _esc_host=${_esc_host//\"/\\\"}
        echo "public_host = \"${_esc_host}\""
      fi
      if [ "${M2_SITE_DATA:-0}" = 1 ]; then
        echo ""
        echo "[plugins]"
        echo "allow_downloads = true"
      fi
    } >/tmp/server-rooms.toml
    SERVER_CONF=/tmp/server-rooms.toml
  fi
  export M2_ROOMS_CONTROL_URL="${M2_ROOMS_CONTROL_URL:-http://127.0.0.1:3452}"
  echo "myth2-entrypoint: M2_ROOMS_ENABLED=1: multi-room mode (control ${M2_ROOMS_CONTROL_URL})"
fi
echo "myth2-entrypoint: mandrake-server $SERVER_CONF ${M2_SERVER_ARGS:-}; mandrake-ws-proxy $PROXY_CONF"

/usr/local/bin/mandrake-server "$SERVER_CONF" ${M2_SERVER_ARGS:-} > >(log server) 2>&1 &
SERVER=$!
/usr/local/bin/mandrake-ws-proxy "$PROXY_CONF" > >(log proxy) 2>&1 &
PROXY=$!
PIDS="$SERVER $PROXY"
TFL=""
if [ -n "$TFL_CONF" ]; then
  /usr/local/bin/mandrake-server "$TFL_CONF" ${M2_TFL_SERVER_ARGS:-} > >(log tfl-server) 2>&1 &
  TFL=$!
  PIDS="$PIDS $TFL"
fi

stop() {
  kill -TERM $PIDS 2>/dev/null
  wait $PIDS 2>/dev/null
}
trap 'echo "myth2-entrypoint: stopping"; stop; exit 0' TERM INT QUIT

wait -n $PIDS
RC=$?
if ! kill -0 "$SERVER" 2>/dev/null; then WHO=mandrake-server
elif [ -n "$TFL" ] && ! kill -0 "$TFL" 2>/dev/null; then WHO="mandrake-server (TFL)"
else WHO=mandrake-ws-proxy; fi
echo "myth2-entrypoint: $WHO exited ($RC); stopping the container"
stop
exit "$RC"
