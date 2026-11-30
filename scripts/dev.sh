#!/usr/bin/env bash
# Builds and runs the dev Factory: `factoryd --dev` (port 7421, data in
# ~/.factory-dev) under its supervisor, as the real one runs, and the
# "Factory Dev" app connected to it. The real Factory
# (port 7420, ~/.factory, Factory.app) keeps running untouched.
#
#   scripts/dev.sh           backend, then app
#   scripts/dev.sh backend   rebuild and restart only the backend
#   scripts/dev.sh app       rebuild and relaunch only the app
#
# Settings the dev backend needs on this computer go in ~/.factory-dev/dev.env,
# one VAR=value per line; every restart starts it with them.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/scripts/lib.sh"
DEV_HOME="$HOME/.factory-dev"
# Stamped like releases, so the app can tell when a newer release is published.
FACTORY_VERSION="$(stamp_version "$DEV_HOME/releases")"
export FACTORY_VERSION
PORT=7421
APP_ID="dev.factory.app.dev"
APP="$ROOT/app/build/Factory Dev.app"

# Whether process $1 is one dev.sh started: its output goes to the dev log.
# Asked of lsof rather than ps, which an agent's sandbox may answer with
# nothing.
dev_process() {
  [[ "$1" =~ ^[0-9]+$ ]] && kill -0 "$1" 2>/dev/null &&
    lsof -a -p "$1" -d 1 -Fn 2>/dev/null | grep -qxF "n$(cd "$DEV_HOME" && pwd -P)/factoryd.log"
}

# Stops the dev supervisor, and so its backend: the one in the pidfile, and
# the one whose backend holds the port (a pidfile lost or overwritten). The
# port must then be free: a second supervisor beside the first would find it
# held.
stop_dev_backend() {
  local pidfile="$1" pids=() pid holder
  pid="$(cat "$pidfile" 2>/dev/null || true)"
  dev_process "$pid" && pids+=("$pid")
  # The backend's process group is its supervisor's.
  for holder in $(lsof -nP -iTCP:"$PORT" -sTCP:LISTEN -t 2>/dev/null || true); do
    pid="$(lsof -a -p "$holder" -d 1 -Fg 2>/dev/null | sed -n 's/^g//p' | head -n 1)"
    dev_process "$holder" && dev_process "$pid" && pids+=("$pid")
  done
  for pid in ${pids[@]+"${pids[@]}"}; do
    kill "$pid" 2>/dev/null || true
  done
  for _ in $(seq 300); do
    [[ ${#pids[@]} == 0 ]] && break
    local running=0
    for pid in ${pids[@]+"${pids[@]}"}; do
      kill -0 "$pid" 2>/dev/null && running=1
    done
    [[ $running == 0 ]] && ! nc -z 127.0.0.1 "$PORT" 2>/dev/null && break
    sleep 0.1
  done
  rm -f "$pidfile"
  if nc -z 127.0.0.1 "$PORT" 2>/dev/null; then
    echo "port $PORT is still in use, so the dev backend wasn't restarted:" >&2
    lsof -nP -iTCP:"$PORT" -sTCP:LISTEN >&2 || true
    exit 1
  fi
}

backend() {
  # With the test person (factoryd's qa-person feature): agents act as the
  # person here through scripts/qa.sh person dev, never on the real Claktory.
  # factoryd on its own, last: built beside the others with
  # --features factoryd/qa-person, cargo leaves the feature out of its program.
  cargo build --manifest-path "$ROOT/Cargo.toml" -p claktory-apps -p claktory-speech
  cargo build --manifest-path "$ROOT/Cargo.toml" -p factoryd --features qa-person
  mkdir -p "$DEV_HOME/bin"
  local pidfile="$DEV_HOME/factoryd.pid"
  stop_dev_backend "$pidfile"
  # The build being replaced is the one the supervisor goes back to if this
  # one keeps stopping, with the helpers it ran with, rather than whatever
  # was there before it.
  if [[ -f "$DEV_HOME/bin/factoryd" ]] && ! cmp -s "$ROOT/target/debug/factoryd" "$DEV_HOME/bin/factoryd"; then
    local program
    for program in factoryd claktory-apps claktory-speech claktory-video-preview; do
      if [[ -f "$DEV_HOME/bin/$program" ]]; then
        mv -f "$DEV_HOME/bin/$program" "$DEV_HOME/bin/$program.previous"
      fi
    done
  fi
  # The supervisor runs ~/.factory-dev/bin/factoryd, which updates replace.
  cp "$ROOT/target/debug/factoryd" "$DEV_HOME/bin/factoryd.new"
  mv -f "$DEV_HOME/bin/factoryd.new" "$DEV_HOME/bin/factoryd"
  # The host that runs apps, which factoryd finds beside itself.
  cp "$ROOT/target/debug/claktory-apps" "$DEV_HOME/bin/claktory-apps.new"
  mv -f "$DEV_HOME/bin/claktory-apps.new" "$DEV_HOME/bin/claktory-apps"
  # Speech recognition for voice messages, which factoryd also finds beside itself.
  cp "$ROOT/target/debug/claktory-speech" "$DEV_HOME/bin/claktory-speech.new"
  mv -f "$DEV_HOME/bin/claktory-speech.new" "$DEV_HOME/bin/claktory-speech"
  # ripgrep for agents' bash (#215), as an install has it: <home>/tools/rg,
  # built once from the pinned crate (scripts/build-rg.sh caches it).
  if [[ "$(uname)" == Darwin && -x "$ROOT/scripts/build-rg.sh" ]]; then
    local rg="${CLAKTORY_RG_CACHE:-$HOME/Library/Caches/claktory-ripgrep}/dev-rg"
    [[ -x "$rg" && "$("$rg" --version | head -1)" == "ripgrep $(sed -n 's/^RG_VERSION=//p' "$ROOT/scripts/build-rg.sh")" ]] ||
      "$ROOT/scripts/build-rg.sh" mac "$rg" --dev
    if ! cmp -s "$rg" "$DEV_HOME/tools/rg"; then
      mkdir -p "$DEV_HOME/tools"
      cp "$rg" "$DEV_HOME/tools/rg.new"
      mv -f "$DEV_HOME/tools/rg.new" "$DEV_HOME/tools/rg"
    fi
  fi
  # jq the same way (scripts/build-jq.sh), built once into its cache.
  if [[ "$(uname)" == Darwin && -x "$ROOT/scripts/build-jq.sh" ]]; then
    local jq="${CLAKTORY_JQ_CACHE:-$HOME/Library/Caches/claktory-jq}/dev-jq"
    [[ -x "$jq" && "$("$jq" --version)" == "jq-$(sed -n 's/^JQ_VERSION=//p' "$ROOT/scripts/build-jq.sh")" ]] ||
      "$ROOT/scripts/build-jq.sh" mac "$jq" --dev
    if ! cmp -s "$jq" "$DEV_HOME/tools/jq"; then
      mkdir -p "$DEV_HOME/tools"
      cp "$jq" "$DEV_HOME/tools/jq.new"
      mv -f "$DEV_HOME/tools/jq.new" "$DEV_HOME/tools/jq"
    fi
  fi
  # Phone-sized video previews (#379), on a Mac: factoryd finds it beside itself.
  local preview_src="$ROOT/app/macos/VideoPreview/main.swift" preview="$ROOT/target/debug/claktory-video-preview"
  if [[ "$(uname)" == Darwin && -f "$preview_src" ]]; then
    if [[ ! -f "$preview" || "$preview_src" -nt "$preview" ]]; then
      xcrun swiftc -target "$(uname -m)-apple-macos12" -O -o "$preview" "$preview_src"
    fi
    cp "$preview" "$DEV_HOME/bin/claktory-video-preview.new"
    mv -f "$DEV_HOME/bin/claktory-video-preview.new" "$DEV_HOME/bin/claktory-video-preview"
  fi
  rm -f "$DEV_HOME/bin/trial.json"
  # The supervisor runs from its own copy: a checkout's target/ can be
  # cleared, or rebuilt from another commit, while it runs.
  cp "$ROOT/target/debug/factoryd" "$DEV_HOME/bin/factoryd-supervisor-run.new"
  mv -f "$DEV_HOME/bin/factoryd-supervisor-run.new" "$DEV_HOME/bin/factoryd-supervisor-run"
  # Own session: the backend outlives this script and whatever ran it. With
  # dev.env's settings (VAR=value lines, the agent browser's say), so a
  # restart keeps them whoever runs it.
  (
    if [[ -f "$DEV_HOME/dev.env" ]]; then
      set -a
      source "$DEV_HOME/dev.env"
      set +a
    fi
    exec perl -MPOSIX -e 'POSIX::setsid(); exec @ARGV' -- "$DEV_HOME/bin/factoryd-supervisor-run" --dev supervise \
      </dev/null >>"$DEV_HOME/factoryd.log" 2>&1
  ) &
  echo $! >"$pidfile"
  # A large home, or a busy computer, can take a while to open.
  for _ in $(seq 600); do
    if nc -z 127.0.0.1 "$PORT" 2>/dev/null; then
      echo "dev backend running on port $PORT (log: $DEV_HOME/factoryd.log)"
      return
    fi
    sleep 0.1
  done
  echo "dev backend didn't start; see $DEV_HOME/factoryd.log" >&2
  exit 1
}

app() {
  (cd "$ROOT/app" && flutter build macos --debug --dart-define=FACTORY_PORT="$PORT" --dart-define=FACTORY_DEV=true --dart-define=FACTORY_VERSION="$FACTORY_VERSION")
  if pgrep -f "Factory Dev.app/Contents/MacOS/" >/dev/null; then
    # Flutter answers the first quit request with "cancelled" and then quits by itself.
    osascript -e "tell application id \"$APP_ID\" to quit" >/dev/null 2>&1 || true
    for _ in $(seq 50); do
      pgrep -f "Factory Dev.app/Contents/MacOS/" >/dev/null || break
      sleep 0.1
    done
    pkill -f "Factory Dev.app/Contents/MacOS/" || true
  fi
  take_build "$ROOT/app/build/macos/Build/Products/Debug/Factory.app" "$APP"
  # The browser helper, in Contents/Helpers where the app looks for it.
  add_browser_host "$APP" dev debug
  make_dev_app "$APP" DebugProfile.entitlements
  # The dev backend lets this build act as the person on its socket
  # (#546 A): its cdhash, pinned beside the last few builds'.
  local cdhash
  cdhash="$(codesign -dv --verbose=4 "$APP" 2>&1 | sed -n 's/^CDHash=//p' | head -n 1)"
  if [[ -n "$cdhash" ]]; then
    mkdir -p "$DEV_HOME"
    { [[ -f "$DEV_HOME/app-pins" ]] && grep -v -x "$cdhash" "$DEV_HOME/app-pins" | tail -n 7; echo "$cdhash"; } >"$DEV_HOME/app-pins.new" || true
    chmod 600 "$DEV_HOME/app-pins.new"
    mv "$DEV_HOME/app-pins.new" "$DEV_HOME/app-pins"
  fi
  # -g: open in the background, never take focus from whoever is working.
  open -g "$APP"
  echo "Claktory Dev launched: $APP"
}

case "${1:-all}" in
  backend) backend ;;
  app) app ;;
  all) backend && app ;;
  *) echo "usage: scripts/dev.sh [backend|app]" >&2; exit 2 ;;
esac
