#!/usr/bin/env bash
# Installs Factory on a Mac, or its backend on a Linux machine (Windows too,
# in WSL 2), from its published releases, with no checkout, Rust or Flutter
# needed:
#
#   curl -fsSL <channel>/install.sh | bash
#
# scripts/publish.sh uploads this file as install.sh with each release, with
# the channel's manifest address filled in below. It downloads the newest
# release, checks it against the manifest, puts it in ~/.factory/releases/ as
# scripts/release.sh would, and installs it with the install-release.sh that
# comes in the release (on Linux, its install-linux.sh: a systemd user
# service and remote access on). Running it again repairs the install. Afterwards the backend checks the channel itself,
# and the app offers each new release.
#
#   curl -fsSL <channel>/install.sh | bash -s -- [--yes] [--json] [--app-only] [--email EMAIL | --show-code]
#
#   --email EMAIL sign this Claktory in to the Claktory account at EMAIL with
#                 no code (#546): the person approves it on one of their
#                 devices signed in to that account, which then connects to it
#                 (`factoryd account authorize`); for agents setting a server up
#   --show-code   for a person at this terminal with no account: a first Linux
#                 install prints a pairing code for their first device and
#                 waits for it there. Never for agents: no code is ever shown
#                 where an agent runs. Not with --yes, --json or --email
#   --yes         ask nothing and wait for nothing, and the Mac's app isn't
#                 opened
#   --json        for agents: implies --yes; what a person would read goes to
#                 stderr, and stdout gets one JSON line, {"ok":true,…} (with
#                 factoryd status's answer) or {"ok":false,"error":…,"message":…}.
#                 Exit codes as factoryd's: 0 done, 3 refused (this machine
#                 can't run it: error "unsupported"), 4 installed but not
#                 running ("not_running", or "port_in_use": another user's
#                 Claktory has its port), 1 anything else ("install_failed").
#   --app-only    on a Mac, only the app, from the release's .dmg, with no
#                 Claktory of its own: it connects to one elsewhere
#   --import BUNDLE [--map OLD=NEW]...
#                 move a Claktory here (#217): install the release held (not
#                 started), run `factoryd import BUNDLE` with the passphrase
#                 asked on the terminal (--map translates folder paths from
#                 the old computer), then start Claktory. Needs a terminal;
#                 not with --json or --app-only.
#   --receive     move a Claktory here over the network (#217): install the
#                 release held, then run `factoryd receive`, which shows the
#                 code to paste into the old computer's Claktory and waits;
#                 once the move is in, start Claktory. Not with --app-only.
#                 With --json, for an agent over ssh: receive's own JSON
#                 lines come through as they happen ({"event":"code"…},
#                 "progress", "confirm"), and the person's yes or no about
#                 the digits is read from this script's stdin, so it must not
#                 be the script itself: run it as
#                   bash -c "$(curl -fsSL <channel>/install.sh)" -- --receive --json
#                 The last line is {"ok":…}: the installer's, once Claktory
#                 runs with the move in, or receive's own when the move
#                 stopped (exit 3 refused, 1 failed, 130 stopped).
#   --receive --email EMAIL
#                 the same move through the Claktory account at EMAIL (#546):
#                 no code and no digits; the person approves it on a device
#                 connected to the old Claktory. Nothing is read from stdin
#                 or the terminal, so an agent can run it with --json piped
#                 or not:
#                   bash -c "$(curl -fsSL <channel>/install.sh)" -- --receive --email EMAIL --json </dev/null
#                 The moved Claktory keeps its own account and devices.
#   --worker VERSION
#                 make this computer one a Claktory's agents can be placed on
#                 (a worker), with the line that Claktory shows when you add a
#                 computer: it brings the join code on stdin, never in the
#                 arguments.
#                   bash -c "$(curl -fsSL <channel>/install.sh)" -- --worker vX.Y.Z <<'CLAKTORY'
#                   <join code>
#                   CLAKTORY
#                 Installs only factoryd and its tools, at exactly VERSION
#                 (home's), from that release's signed manifest, into
#                 ~/.claktory-worker (releases/VERSION, with bin/factoryd and
#                 bin/tools linking to it); joins with `factoryd worker
#                 --join`; then keeps `factoryd worker` running as a
#                 LaunchAgent (com.claktory.worker) or a systemd user service
#                 (claktory-worker.service). Never as root. Running it again
#                 joins again, with a new key. Exit codes: 0 joined and
#                 running, 3 refused, 1 failed, 4 joined but not running.
#   FACTORY_UPDATE_URL=<manifest url>  another channel, such as a file:// one
#   install-online.sh --download-only DIR   only download and check the
#                                           release, into DIR/<version>
#
# factoryd, the backend's command, ends up on PATH: a link in ~/.local/bin,
# or /usr/local/bin when run as root.

# Under sh (dash on Debian and Ubuntu) nothing below would work: say so before
# anything is parsed that sh can't read.
if [ -z "${BASH_VERSION:-}" ]; then
  echo "This installer needs bash: run the line again with bash, as in  bash -c \"\$(curl -fsSL https://claktory.com/install.sh)\"" >&2
  exit 3
fi
set -euo pipefail

# Filled in by scripts/publish.sh.
MANIFEST_URL=""

JSON=false
YES=false
# Piped into bash (curl … | bash), the script is its stdin: nothing else
# can be read from there.
SCRIPT_ON_STDIN=false
[[ -n "${BASH_SOURCE[0]:-}" || -n "${BASH_EXECUTION_STRING:-}" ]] || SCRIPT_ON_STDIN=true

# A string as JSON: quoted, with quotes, backslashes and control characters
# escaped.
json_string() {
  local text="$1"
  text="${text//\\/\\\\}"
  text="${text//\"/\\\"}"
  text="${text//$'\n'/\\n}"
  text="${text//$'\t'/ }"
  text="$(tr -d '\000-\037' <<<"$text")"
  printf '"%s"' "$text"
}

# Stops with ERROR (a code for agents) and EXIT, saying why (unless it's been
# said: --said).
stop() {
  local error="$1" code="$2" message="$3"
  if $JSON; then
    printf '{"ok":false,"error":"%s","message":%s}\n' "$error" "$(json_string "$message")"
  fi
  [[ "${4:-}" == --said ]] || echo "$message" >&2
  exit "$code"
}
fail() { stop install_failed 1 "Claktory can't be installed: $*"; }
refuse() { stop unsupported 3 "Claktory can't be installed: $*"; }

# What a person reads: stdout, or stderr when stdout is for JSON.
say() { if $JSON; then echo "$@" >&2; else echo "$@"; fi; }

file_size() { if [[ "$(uname -s)" == Darwin ]]; then stat -f %z "$1"; else stat -c %s "$1"; fi; }
file_sha256() { { shasum -a 256 "$1" 2>/dev/null || sha256sum "$1"; } | cut -d' ' -f1; }

# A Linux machine has no plutil: the manifest is read as scripts/publish.sh
# writes it, a key on each line, and one line per Linux build:
#     "x86_64": {"url": "…", "sha256": "…", "size": 123},
top_field() { sed -n "s/^  \"$1\": \"\{0,1\}\([^\",]*\)\"\{0,1\},\{0,1\}\$/\1/p" "$2" | head -n 1; }
linux_field() { sed -n "s/.*\"$1\": \"\{0,1\}\([^\",}]*\).*/\1/p" <<<"$2"; }

# "15.7.3" -> 15007, to compare macOS versions.
macos_number() {
  local major minor
  IFS=. read -r major minor _ <<<"$1"
  echo $((10#${major:-0} * 1000 + 10#${minor:-0}))
}

main() {
  local url="${FACTORY_UPDATE_URL:-$MANIFEST_URL}" download_only="" app_only=false import_bundle="" receive=false email="" show_code=false
  local import_maps=()
  if [[ "${1:-}" == --worker ]]; then
    (($# == 2)) || stop usage 3 "--worker takes only the version of the Claktory to join: run the line that Claktory showed you, as it is."
    install_worker "$url" "$2"
    return
  fi
  while (($#)); do
    case "$1" in
      --yes) YES=true ;;
      --json) JSON=true YES=true ;;
      --app-only) app_only=true ;;
      --download-only)
        download_only="${2:-}"
        [[ -n "$download_only" ]] || stop usage 3 "--download-only needs a folder."
        shift
        ;;
      --import)
        import_bundle="${2:-}"
        [[ -n "$import_bundle" ]] || stop usage 3 "--import needs the move bundle's file."
        shift
        ;;
      --map)
        [[ "${2:-}" == *=* ]] || stop usage 3 "--map takes /old/path=/new/path."
        import_maps+=(--map "$2")
        shift
        ;;
      --receive) receive=true ;;
      --email)
        email="${2:-}"
        [[ "$email" == *@* ]] || stop usage 3 "--email takes your Claktory account's address, like you@example.com."
        shift
        ;;
      --show-code) show_code=true ;;
      --worker) stop usage 3 "--worker goes alone, with the version of the Claktory to join: run the line that Claktory showed you, as it is." ;;
      *) stop usage 3 "install.sh doesn't know $1. It takes --yes, --json, --app-only, --email EMAIL, --show-code, --import BUNDLE [--map OLD=NEW], --receive, --worker VERSION and --download-only DIR." ;;
    esac
    shift
  done
  if $show_code; then
    $YES && stop usage 3 "--show-code waits at this terminal for your first device: no --yes or --json."
    [[ -z "$email" ]] || stop usage 3 "--show-code and --email are two ways to connect your first device: use one."
    [[ -r /dev/tty ]] || refuse "--show-code waits at this terminal for your first device, which needs one."
  fi
  if [[ -n "$import_bundle" ]] && $receive; then
    stop usage 3 "--import and --receive are two ways to move a Claktory here: use one."
  fi
  if [[ -n "$import_bundle" ]]; then
    $JSON && stop usage 3 "--import asks for the bundle's passphrase, so it needs a person's terminal: no --json. An agent runs factoryd import itself."
    $app_only && stop usage 3 "--import brings a whole Claktory, not only the app: no --app-only."
    [[ -z "$download_only" ]] || stop usage 3 "--import and --download-only don't mix."
    [[ -f "$import_bundle" ]] || refuse "there's no file at $import_bundle. Copy the move bundle here first (scp, say), then install with --import again."
    [[ -r /dev/tty ]] || refuse "--import asks for the bundle's passphrase, which needs a terminal."
    import_bundle="$(cd "$(dirname "$import_bundle")" && pwd)/$(basename "$import_bundle")"
    YES=true
  fi
  if $receive; then
    $app_only && stop usage 3 "--receive brings a whole Claktory, not only the app: no --app-only."
    [[ -z "$download_only" ]] || stop usage 3 "--receive and --download-only don't mix."
    $show_code && stop usage 3 "--receive brings the old Claktory's devices with it: no --show-code."
    if [[ -n "$email" ]]; then
      : # approved on the person's device: nothing to read here
    elif $JSON; then
      ! $SCRIPT_ON_STDIN || stop usage 3 "--receive --json reads the person's yes or no on stdin, and piped into bash that's the script itself: run it as bash -c \"\$(curl -fsSL <this script's address>)\" -- --receive --json"
    else
      [[ -r /dev/tty ]] || refuse "--receive confirms the move's digits, which needs a terminal (or --json, for an agent)."
    fi
    YES=true
  fi
  [[ -n "$url" ]] || fail "this installer doesn't know where releases are published (set FACTORY_UPDATE_URL)."
  local os
  os="$(uname -s)"
  [[ "$os" == Darwin || "$os" == Linux ]] || refuse "Claktory runs on macOS and Linux."
  [[ "$os" == Darwin ]] || ! $app_only || refuse "--app-only is for a Mac: on Linux, Claktory has no app, only what the app connects to."

  # Global, for the trap that runs after main returns.
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  say "Reading $url"
  curl -fsSL --proto '=https,file' "$url" -o "$work/latest.json" || fail "couldn't read $url"
  local version backend tarball sha256 size min_macos="" archs="" arch
  arch="$(uname -m)"
  if [[ "$os" == Linux ]]; then
    case "$arch" in
      x86_64 | amd64) arch=x86_64 ;;
      aarch64 | arm64) arch=aarch64 ;;
      *) refuse "Claktory runs on x86_64 and aarch64 Linux, and this machine is $arch." ;;
    esac
    version="$(top_field version "$work/latest.json")"
    backend="$(top_field backend "$work/latest.json")"
    local build
    build="$(grep "^    \"$arch\": {" "$work/latest.json" || true)"
    [[ -n "$build" || -z "$version" ]] || refuse "Claktory $version has no build for Linux $arch."
    tarball="$(linux_field url "$build")"
    sha256="$(linux_field sha256 "$build")"
    size="$(linux_field size "$build")"
  else
    field() { plutil -extract "$1" raw -o - "$work/latest.json" 2>/dev/null || true; }
    version="$(field version)"
    backend="$(field backend)"
    if $app_only; then
      tarball="$(field dmg.url)"
      sha256="$(field dmg.sha256)"
      size="$(field dmg.size)"
      [[ -n "$tarball" || -z "$version" ]] || fail "Claktory $version has no .dmg to install the app from."
    else
      tarball="$(field url)"
      sha256="$(field sha256)"
      size="$(field size)"
    fi
    min_macos="$(field min_macos)"
    archs="$(plutil -extract archs json -o - "$work/latest.json" 2>/dev/null || true)"
  fi
  [[ "$version" =~ ^[A-Za-z0-9.-]+$ && -n "$tarball" && -n "$sha256" ]] || fail "the manifest at $url is incomplete."
  [[ "$backend" =~ ^[A-Za-z0-9.-]+$ ]] || backend="$version"

  if [[ -n "$min_macos" ]]; then
    local here
    here="$(sw_vers -productVersion)"
    (($(macos_number "$here") >= $(macos_number "$min_macos"))) || refuse "it needs macOS $min_macos or later, and this Mac has $here."
  fi
  if [[ -n "$archs" && "$archs" != *"\"$arch\""* ]]; then
    refuse "this release is built for $archs, and this Mac is $arch."
  fi

  # A Mac with its own Claktory has the app already, beside it.
  if $app_only && [[ -x "$HOME/.factory/bin/factoryd" && -d "$HOME/Applications/Factory.app" ]]; then
    say "This Mac already has Claktory, with its own agents: ~/Applications/Factory.app."
    $JSON && printf '{"ok":true,"app":%s,"version":"%s","own_claktory":true}\n' "$(json_string "$HOME/Applications/Factory.app")" "$version"
    return
  fi

  say "Downloading Claktory $version"
  local progress=--progress-bar
  $JSON && progress=-s
  curl -fSL "$progress" --proto '=https,file' "$tarball" -o "$work/download" || fail "couldn't download $tarball"
  [[ -z "$size" || "$(file_size "$work/download")" == "$size" ]] || fail "the download's size doesn't match the manifest."
  [[ "$(file_sha256 "$work/download")" == "$(tr 'A-F' 'a-f' <<<"$sha256")" ]] ||
    fail "the download doesn't match the manifest's SHA-256."
  if $app_only; then
    install_app_only "$version"
    return
  fi
  mkdir -p "$work/release"
  # On a Mac, the system's tar, as the updater uses: the Mac tarball is xz
  # (#454), which it reads by content despite -z; a GNU tar earlier in the
  # PATH wouldn't. Linux tarballs stay gzip.
  if [[ "$os" == Linux ]]; then tar -xzf "$work/download" -C "$work/release"; else /usr/bin/tar -xzf "$work/download" -C "$work/release"; fi
  if [[ "$os" == Linux ]]; then
    [[ -f "$work/release/factoryd" && -f "$work/release/install-linux.sh" ]] || fail "the release is incomplete."
  else
    [[ -f "$work/release/factoryd" && -d "$work/release/Factory.app" && -f "$work/release/install-release.sh" ]] ||
      fail "the release is incomplete."
    codesign --verify --deep --strict "$work/release/Factory.app" || fail "the app's signature doesn't verify."
    if [[ -d "$work/release/supervisor/Claktory Agents.app" ]]; then
      codesign --verify --deep --strict "$work/release/supervisor/Claktory Agents.app" || fail "the supervisor's signature doesn't verify."
    fi
  fi
  echo "$backend" >"$work/release/backend-version"
  # Windows, through WSL 2 (#476): the release's own checks of WSL and the
  # Windows disk under it, before anything goes into ~/.factory. Unsafe states
  # stop here with what to do; notes are passed on.
  if [[ "$os" == Linux && -z "$download_only" && -f "$work/release/claktory-wsl.sh" ]] && bash "$work/release/claktory-wsl.sh" is-wsl; then
    local wsl_out wsl_status=0
    wsl_out="$(bash "$work/release/claktory-wsl.sh" preflight 2>&1)" || wsl_status=$?
    if ((wsl_status != 0)); then
      [[ "$(wc -l <<<"$wsl_out")" -le 1 ]] || say "$(sed '$d' <<<"$wsl_out")"
      stop unsupported 3 "$(tail -n 1 <<<"$wsl_out")"
    fi
    [[ -z "$wsl_out" ]] || say "$wsl_out"
    export CLAKTORY_WSL_CHECKED=1
  fi

  local releases="$HOME/.factory/releases"
  [[ -n "$download_only" ]] && releases="$download_only"
  mkdir -p "$releases"
  rm -rf "${releases:?}/$version"
  mv "$work/release" "$releases/$version"
  if [[ -n "$download_only" ]]; then
    say "Claktory $version downloaded to $releases/$version"
    $JSON && printf '{"ok":true,"version":"%s","release":%s}\n' "$version" "$(json_string "$releases/$version")"
    return
  fi
  # Named only once complete, as scripts/release.sh does.
  echo "$version" >"$releases/latest.new"
  mv -f "$releases/latest.new" "$releases/latest"

  mkdir -p "$work/out"
  if [[ -n "$import_bundle" ]] || $receive; then
    # A move brings a whole Claktory: never stop one already running here
    # (installing held would). One held by a move that stopped carries on.
    if [[ -x "$HOME/.factory/bin/factoryd" ]] && "$HOME/.factory/bin/factoryd" status >/dev/null 2>&1; then
      refuse "this computer already runs a Claktory, and moving brings another here. Move to a computer without one."
    fi
    grep -q -- --hold "$releases/$version/install-linux.sh" 2>/dev/null || grep -q -- --hold "$releases/$version/install-release.sh" 2>/dev/null ||
      refuse "Claktory $version can't move a Claktory in yet; it needs a newer release."
    local installer="install-linux.sh" installer_args=(--no-pair)
    [[ "$os" == Linux ]] || { installer="install-release.sh"; installer_args=(); }
    say "Installing Claktory $version, held: it starts once the move is in."
    bash "$releases/$version/$installer" "$releases/$version" "${installer_args[@]+"${installer_args[@]}"}" --hold </dev/null >&2 ||
      fail "the release's installer stopped; see above."
  fi
  if [[ -n "$import_bundle" ]]; then
    local pass
    IFS= read -r -s -p "The move bundle's passphrase: " pass </dev/tty >&2 || refuse "--import needs the passphrase."
    echo >&2
    local import_status=0
    printf '%s' "$pass" | "$HOME/.factory/bin/factoryd" import "$import_bundle" --passphrase-stdin ${import_maps[@]+"${import_maps[@]}"} >&2 || import_status=$?
    pass=""
    if ((import_status == 3)); then
      stop import_refused 3 "the import was refused; see above. Nothing changed." --said
    elif ((import_status != 0)); then
      stop import_failed 1 "the import didn't finish. Run this same install command again to resume it, or undo it with: $HOME/.factory/bin/factoryd import --abandon"
    fi
    say "The move bundle is in; starting Claktory."
  elif $receive; then
    # factoryd receive shows the move code (and a QR) and waits for the old
    # computer; its yes/no about the digits is read from the terminal, since
    # this script's own stdin is the curl pipe. With --email it asks the
    # person's account instead, approved on their device, and reads nothing.
    local receive_status=0 receive_args=() receive_in=/dev/tty
    [[ -z "$email" ]] || receive_args=(--email "$email") receive_in=/dev/null
    if $JSON; then
      # Its events go out as they come; its own last line is kept, and
      # given only if the move stops here (else the installer's follows).
      set +e
      # The person's yes or no comes on this script's stdin; with --email nothing does.
      if [[ -n "$email" ]]; then exec 3</dev/null; else exec 3<&0; fi
      "$HOME/.factory/bin/factoryd" receive ${receive_args[@]+"${receive_args[@]}"} --json <&3 | while IFS= read -r line; do
        case "$line" in
          '{"ok":'*) printf '%s\n' "$line" >"$work/receive-end" ;;
          *) printf '%s\n' "$line" ;;
        esac
      done
      receive_status="${PIPESTATUS[0]}"
      exec 3<&-
      set -e
      if ((receive_status != 0)); then
        if [[ -s "$work/receive-end" ]]; then cat "$work/receive-end"; else printf '{"ok":false,"error":"receive_failed","message":"the move didn'"'"'t finish."}\n'; fi
        exit "$receive_status"
      fi
    else
      "$HOME/.factory/bin/factoryd" receive ${receive_args[@]+"${receive_args[@]}"} <"$receive_in" >&2 || receive_status=$?
    fi
    if ((receive_status == 130)); then
      stop receive_stopped 130 "Stopped before the move finished. Claktory stays installed but not started; run this same command again to carry on."
    elif ((receive_status == 3)); then
      stop receive_refused 3 "the move didn't go ahead (refused or called off; see above). Nothing changed here: Claktory stays installed but not started, and running this same command again starts over$([[ -n "$email" ]] && echo ", asking your account again" || echo " with a new code")."
    elif ((receive_status != 0)); then
      stop receive_failed 1 "the move didn't finish; see above. Run this same command again to carry on where it stopped."
    fi
    say "The move is done; starting Claktory."
    # It came signed in, with its devices: no first-device setup after it.
    email=""
  fi
  if [[ "$os" == Linux ]]; then
    local pair=() status=0
    $YES && pair+=(--no-pair)
    $show_code && pair+=(--show-code)
    [[ -z "$email" ]] || pair+=(--email "$email")
    # Its own words go to the person; the last of them, when it fails, is why.
    # tee runs as a job of its own, reading a FIFO, so it can be waited for:
    # a refusal that exits at once still has its words read, and its code
    # kept (a process substitution can't be waited for in every bash).
    : >"$work/out/errors"
    mkfifo "$work/out/stderr"
    tee "$work/out/errors" <"$work/out/stderr" >&2 &
    local tee_pid=$!
    if $JSON; then
      CLAKTORY_INSTALL_OUT="$work/out" bash "$releases/$version/install-linux.sh" "$releases/$version" "${pair[@]}" </dev/null \
        >&2 2>"$work/out/stderr" || status=$?
    else
      CLAKTORY_INSTALL_OUT="$work/out" bash "$releases/$version/install-linux.sh" "$releases/$version" "${pair[@]}" </dev/null \
        2>"$work/out/stderr" || status=$?
    fi
    wait "$tee_pid" || true
    if ((status != 0)); then
      local why
      why="$({ grep -v '^$' "$work/out/errors" 2>/dev/null || true; } | tail -n 1)"
      [[ -n "$why" ]] || why="Claktory can't be installed: its installer stopped ($status)."
      case "$status:$why" in
        3:*) stop unsupported 3 "$why" --said ;;
        4:*"already uses port"*) stop port_in_use 4 "$why" --said ;;
        4:*) stop not_running 4 "$why" --said ;;
        *) stop install_failed 1 "$why" --said ;;
      esac
    fi
    answer "$(cat "$work/out/cli" 2>/dev/null || true)" ""
    return
  fi

  # A Mac: install-release.sh's own last line would only say it again.
  local open=--open
  $YES && open=""
  bash "$releases/$version/install-release.sh" "$releases/$version" $open </dev/null >/dev/null ||
    fail "the release's installer stopped; see above."
  # This Mac has a Claktory of its own now, not only the app (--app-only's mark).
  defaults delete dev.factory.app ClaktoryAppOnly >/dev/null 2>&1 || true
  local bin="$HOME/.factory/bin/factoryd"
  waited_status "$bin" ||
    stop not_running 4 "Claktory is installed but isn't running: $(mac_stopped_reason). Its log: ~/.factory/factoryd.log"
  local cli
  cli="$(link_cli "$bin")"
  if [[ -n "$email" ]]; then
    # The no-code setup (#546): waits a while for the person's approval.
    "$bin" account authorize --email "$email" </dev/null >&2 || true
  fi
  if $YES; then
    say "Claktory $version is installed in ~/Applications and running."
  else
    say "Claktory $version is installed in ~/Applications and open."
  fi
  say_cli "$cli"
  if ! xcode-select -p >/dev/null 2>&1; then
    say "Agents need git and other developer tools: run  xcode-select --install"
  fi
  answer "$cli" "$HOME/Applications/Factory.app"
}

# Waits up to 30 seconds for the backend BIN to answer factoryd status;
# its answer in $work/out/status.json.
waited_status() {
  local _
  for _ in $(seq 150); do
    "$1" status --json >"$work/out/status.json" 2>/dev/null && return 0
    sleep 0.2
  done
  return 1
}

# Why a Mac's backend stopped, from its log's last word on it.
mac_stopped_reason() {
  local reason
  reason="$(tail -n 200 "$HOME/.factory/factoryd.log" 2>/dev/null | sed -n 's/.*factoryd stopped error=//p' | tail -n 1)"
  [[ -n "$reason" ]] || reason="it didn't start"
  echo "$reason"
}

# Links factoryd onto PATH: /usr/local/bin for root, else ~/.local/bin; never
# over another program of that name. Prints the command's path.
link_cli() {
  local bin="$1" dir="$HOME/.local/bin"
  [[ "$(id -u)" == 0 ]] && dir=/usr/local/bin
  if mkdir -p "$dir" 2>/dev/null && { [[ -L "$dir/factoryd" ]] || [[ ! -e "$dir/factoryd" ]]; }; then
    ln -sfn "$bin" "$dir/factoryd"
    echo "$dir/factoryd"
  else
    echo "$bin"
  fi
}

# Says where factoryd is, and how to reach it when it isn't on PATH.
say_cli() {
  local dir
  dir="$(dirname "$1")"
  case ":$PATH:" in
    *":$dir:"*) say "Its command, factoryd, is in $dir." ;;
    *) say "Its command, factoryd, is in $dir, which isn't on your PATH: add  export PATH=\"$dir:\$PATH\"  to your shell's profile (~/.zprofile)." ;;
  esac
}

# The --json answer: factoryd status's, with where its command and app are.
answer() {
  $JSON || return 0
  local cli="$1" app="$2" status on_path=false extra
  # Read again now: an --email sign-in ran after the first read, and the
  # answer says where the account stands at the end.
  if [[ -n "$cli" ]] && "$cli" status --json >"$work/out/status.json.now" 2>/dev/null; then
    mv -f "$work/out/status.json.now" "$work/out/status.json"
  fi
  status="$(cat "$work/out/status.json" 2>/dev/null || true)"
  [[ "$status" == "{"*"}" ]] || status='{}'
  status="$(sed -e 's/"ok":true,//' -e 's/,"ok":true}/}/' -e 's/^{"ok":true}$/{}/' <<<"$status")"
  case ":$PATH:" in *":$(dirname "$cli"):"*) on_path=true ;; esac
  extra="\"ok\":true,\"factoryd\":$(json_string "$cli"),\"on_path\":$on_path"
  [[ -n "$app" ]] && extra="$extra,\"app\":$(json_string "$app")"
  if [[ "$status" == "{}" ]]; then
    echo "{$extra}"
  else
    echo "{$extra,${status#\{}"
  fi
}

# --app-only: the app from the .dmg in $work/download, with no Claktory of its
# own on this Mac. The app reads ClaktoryAppOnly at its first launch and
# offers to connect to a Claktory elsewhere instead of setting one up here.
install_app_only() {
  local version="$1" mount="$work/mount" dir=/Applications app
  mkdir -p "$mount"
  # Its errors only when it fails: newer macOS warns that its options are deprecated.
  hdiutil attach -nobrowse -readonly -noautoopen -mountpoint "$mount" "$work/download" >/dev/null 2>"$work/attach.log" ||
    fail "couldn't open the .dmg: $(grep -v -i deprecated "$work/attach.log" | tail -n 1)"
  trap 'hdiutil detach -quiet "$work/mount" 2>/dev/null || true; rm -rf "$work"' EXIT
  [[ -d "$mount/Claktory.app" ]] || fail "the .dmg has no Claktory.app."
  codesign --verify --deep --strict "$mount/Claktory.app" || fail "the app's signature doesn't verify."
  [[ -w "$dir" ]] || dir="$HOME/Applications"
  mkdir -p "$dir"
  app="$dir/Claktory.app"
  rm -rf "$app.new"
  ditto "$mount/Claktory.app" "$app.new" || fail "couldn't copy the app to $dir."
  rm -rf "$app.old"
  [[ ! -e "$app" ]] || mv "$app" "$app.old"
  mv "$app.new" "$app"
  rm -rf "$app.old"
  hdiutil detach -quiet "$mount" 2>/dev/null || true
  # Not on a Mac with its own Claktory (the app ignores it there too).
  [[ -x "$HOME/.factory/bin/factoryd" ]] || defaults write dev.factory.app ClaktoryAppOnly -bool true
  if $YES; then
    say "Claktory $version is installed in $dir. Open it to connect to your Claktory."
  else
    open "$app" || true
    say "Claktory $version is installed in $dir and open: connect it to your Claktory there."
  fi
  $JSON && printf '{"ok":true,"app":%s,"version":"%s"}\n' "$(json_string "$app")" "$version"
  return 0
}

# The release keys factoryd pins (crates/factoryd/src/channel.rs,
# RELEASE_KEYS; scripts/publish.sh refuses to upload this file when they
# differ): "<id> <base64 ed25519 public key>" per line.
RELEASE_KEYS='claktory-release-1 1XSGB3t02Vb1Jy23RSfzXk+lF+vGynERpSbLzd6ZlbU=
claktory-release-recovery-1 aGdAkbnB7pkB/dRRfPnkFKfKyWzPs+cF7FVHMlb7JpM='

# Whether SIG (the sidecar, "<key id>:<base64 signature>") is a pinned
# key's ed25519 signature of FILE's exact bytes, as factoryd checks it: with
# OpenSSL 3 or later, or else Python 3 (a Mac's openssl can't check ed25519 ones).
manifest_signed() {
  local file="$1" sig="$2" id signature key
  id="$(cut -d: -f1 "$sig")"
  signature="$(cut -d: -f2- "$sig" | tr -d ' \n\r')"
  key="$(awk -v id="$id" '$1 == id { print $2 }' <<<"$RELEASE_KEYS")"
  [[ -n "$key" && -n "$signature" ]] || return 1
  if openssl version 2>/dev/null | grep -Eq '^OpenSSL ([3-9]|[1-9][0-9])\.'; then
    # The key as DER: the fixed SubjectPublicKeyInfo prefix for ed25519, then its 32 bytes.
    { printf '\060\052\060\005\006\003\053\145\160\003\041\000'; base64 -d <<<"$key"; } >"$work/key.der" 2>/dev/null || return 1
    base64 -d <<<"$signature" >"$work/sig.bin" 2>/dev/null || return 1
    openssl pkey -pubin -inform DER -in "$work/key.der" -out "$work/key.pem" 2>/dev/null &&
      openssl pkeyutl -verify -pubin -inkey "$work/key.pem" -rawin -in "$file" -sigfile "$work/sig.bin" >/dev/null 2>&1
  elif python3 -c 'import hashlib' 2>/dev/null; then
    python3 - "$file" "$key" "$signature" <<'PY'
import base64, hashlib, sys
# RFC 8032's ed25519 verification, in extended coordinates.
p = 2**255 - 19
L = 2**252 + 27742317777372353535851937790883648493
d = -121665 * pow(121666, p - 2, p) % p
I = pow(2, (p - 1) // 4, p)
def recover_x(y, sign):
    xx = (y * y - 1) * pow(d * y * y + 1, p - 2, p) % p
    x = pow(xx, (p + 3) // 8, p)
    if (x * x - xx) % p:
        x = x * I % p
    if (x * x - xx) % p or (x == 0 and sign):
        return None
    return p - x if x & 1 != sign else x
def point(b):
    if len(b) != 32:
        return None
    y = int.from_bytes(b, "little")
    sign, y = y >> 255, y & ((1 << 255) - 1)
    x = recover_x(y, sign) if y < p else None
    return None if x is None else (x, y, 1, x * y % p)
def add(P, Q):
    a = (P[1] - P[0]) * (Q[1] - Q[0]) % p
    b = (P[1] + P[0]) * (Q[1] + Q[0]) % p
    c = 2 * d * P[3] * Q[3] % p
    e = 2 * P[2] * Q[2] % p
    E, F, G, H = b - a, e - c, e + c, b + a
    return (E * F % p, G * H % p, F * G % p, E * H % p)
def times(s, P):
    Q = (0, 1, 1, 0)
    while s:
        if s & 1:
            Q = add(Q, P)
        P, s = add(P, P), s >> 1
    return Q
def same(P, Q):
    return (P[0] * Q[2] - Q[0] * P[2]) % p == 0 and (P[1] * Q[2] - Q[1] * P[2]) % p == 0
by = 4 * pow(5, p - 2, p) % p
B = (recover_x(by, 0), by, 1, recover_x(by, 0) * by % p)
message = open(sys.argv[1], "rb").read()
public, signature = base64.b64decode(sys.argv[2]), base64.b64decode(sys.argv[3])
A, R = point(public), point(signature[:32])
S = int.from_bytes(signature[32:], "little")
if A is None or R is None or len(signature) != 64 or S >= L:
    sys.exit(1)
h = int.from_bytes(hashlib.sha512(signature[:32] + public + message).digest(), "little") % L
sys.exit(0 if same(times(S, B), add(R, times(h, A))) else 1)
PY
  else
    refuse "checking the release's signature needs OpenSSL 3 or Python 3, and this computer has neither."
  fi
}

# --worker VERSION: factoryd at home's VERSION in ~/.claktory-worker, joined
# with the code on stdin, then kept running as a service.
install_worker() {
  local url="$1" version="$2" os arch dir="$HOME/.claktory-worker" code
  [[ "$version" =~ ^v?[A-Za-z0-9.-]+$ ]] || stop usage 3 "--worker takes the version of the Claktory to join, like v0.1.31: run the line that Claktory showed you, as it is."
  [[ "$(id -u)" != 0 ]] || refuse "a computer joins as the user its agents will work as, never root: run the line again as that user."
  os="$(uname -s)" arch="$(uname -m)"
  case "$os:$arch" in
    Darwin:arm64) ;;
    Darwin:*) refuse "Claktory runs on Macs with Apple silicon, and this Mac is $arch." ;;
    Linux:x86_64 | Linux:amd64) arch=x86_64 ;;
    Linux:aarch64 | Linux:arm64) arch=aarch64 ;;
    Linux:*) refuse "Claktory runs on x86_64 and aarch64 Linux, and this machine is $arch." ;;
    *) refuse "a computer for agents runs macOS or Linux." ;;
  esac
  command -v git >/dev/null || refuse "agents need git on this computer: install it first$([[ "$os" == Darwin ]] && echo " (xcode-select --install)"), then run the line again."
  if [[ "$os" == Linux ]]; then
    command -v systemctl >/dev/null || refuse "it needs systemd, to keep the worker running."
    export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
    systemctl --user show-environment >/dev/null 2>&1 ||
      refuse "systemd doesn't run a session for $(id -un) (systemctl --user doesn't answer). Log in over ssh or a terminal, not su or sudo, and run the line again."
  fi
  # The code: one line on stdin, never echoed, never an argument.
  ! $SCRIPT_ON_STDIN || stop usage 3 "--worker reads its join code on stdin, and piped into bash that's the script itself: run the line that Claktory showed you, as it is."
  if [[ -t 0 ]]; then
    IFS= read -r -s -p "The join code Claktory showed you: " code || code=""
    echo >&2
  else
    IFS= read -r code || true
  fi
  code="${code//[$'\r\t ']/}"
  [[ -n "$code" ]] || stop usage 3 "no join code came with the line: copy the whole line from Claktory again, through to CLAKTORY."

  [[ -n "$url" ]] || fail "this installer doesn't know where releases are published (set FACTORY_UPDATE_URL)."
  # Home's own version, never just the newest: a GitHub channel's other
  # releases are beside its latest one.
  local dev_channel=false
  if [[ "$version" == dev ]]; then
    dev_channel=true
    # A dev Claktory's builds are published only to a test channel in a folder.
    [[ "$url" == file://* ]] || refuse "this is a dev build of Claktory: its agents' computers install from a test channel (FACTORY_UPDATE_URL=file://…/latest.json)."
  else
    url="$(sed -E "s#/releases/latest/download/#/releases/download/$version/#" <<<"$url")"
  fi
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  say "Reading $url"
  curl -fsSL --proto '=https,file' "$url" -o "$work/latest.json" || fail "couldn't read $url: is $version a published release?"
  if [[ "$url" != file://* ]]; then
    curl -fsSL --proto '=https' "$url.sig" -o "$work/latest.json.sig" || fail "couldn't read the release's signature, $url.sig."
    manifest_signed "$work/latest.json" "$work/latest.json.sig" ||
      fail "the release's manifest isn't signed by Claktory, so nothing was installed."
  fi
  local got tarball sha256 size
  if [[ "$os" == Linux ]]; then
    got="$(top_field version "$work/latest.json")"
    local build
    build="$(grep "^    \"$arch\": {" "$work/latest.json" || true)"
    tarball="$(linux_field url "$build")" sha256="$(linux_field sha256 "$build")" size="$(linux_field size "$build")"
  else
    field() { plutil -extract "$1" raw -o - "$work/latest.json" 2>/dev/null || true; }
    got="$(field version)" tarball="$(field url)" sha256="$(field sha256)" size="$(field size)"
  fi
  $dev_channel || [[ "$got" == "$version" ]] || fail "the manifest at $url is for ${got:-no version}, not $version."
  if $dev_channel; then
    [[ "$got" =~ ^[A-Za-z0-9][A-Za-z0-9._+-]*$ ]] || fail "the test channel's manifest has no usable version."
    version="$got"
  fi
  [[ -n "$tarball" && -n "$sha256" ]] || refuse "Claktory $version has no build for $os $arch."

  say "Downloading Claktory $version"
  curl -fsSL --proto '=https,file' "$tarball" -o "$work/download" || fail "couldn't download $tarball"
  [[ -z "$size" || "$(file_size "$work/download")" == "$size" ]] || fail "the download's size doesn't match the manifest."
  [[ "$(file_sha256 "$work/download")" == "$(tr 'A-F' 'a-f' <<<"$sha256")" ]] || fail "the download doesn't match the manifest's SHA-256."
  mkdir -p "$work/release"
  if [[ "$os" == Linux ]]; then
    tar -xzf "$work/download" -C "$work/release" factoryd tools 2>/dev/null || tar -xzf "$work/download" -C "$work/release"
  else
    # The whole tarball: factoryd and tools are stored as hard links to the
    # app's copies inside it, which a selective extract can't resolve.
    /usr/bin/tar -xf "$work/download" -C "$work/release" || fail "couldn't unpack the release."
  fi
  [[ -f "$work/release/factoryd" && -d "$work/release/tools" ]] || fail "the release is incomplete."
  if [[ "$os" == Darwin ]]; then
    local program
    for program in "$work/release/factoryd" "$work/release/tools/"*; do
      [[ -f "$program" && -x "$program" ]] || continue
      if $dev_channel; then
        codesign --verify --strict "$program" 2>/dev/null || fail "$(basename "$program")'s signature doesn't verify."
      else
        # Any Apple-anchored signer: the signed manifest's SHA-256 is what
        # proves the download is Claktory's, and the team ID stays out of
        # this public script.
        codesign --verify --strict -R='anchor apple generic' "$program" 2>/dev/null || fail "$(basename "$program")'s signature doesn't verify."
      fi
    done
  fi

  # Its own folder, the worker's: private, as the worker keeps it.
  # An agent that ran here before could have made these links, to have the
  # removals below delete somewhere else.
  local part
  for part in "$dir" "$dir/releases" "$dir/bin"; do
    [[ ! -L "$part" ]] || fail "$part is a link, not a folder: nothing was installed."
  done
  (umask 077 && mkdir -p "$dir/releases" "$dir/bin")
  chmod 700 "$dir"
  rm -rf -- "$dir/releases/$version.new" "$dir/releases/$version"
  mkdir -p "$dir/releases/$version.new"
  mv "$work/release/factoryd" "$work/release/tools" "$dir/releases/$version.new/"
  mv "$dir/releases/$version.new" "$dir/releases/$version"
  ln -sfn "../releases/$version/factoryd" "$dir/bin/factoryd"
  ln -sfn "../releases/$version/tools" "$dir/bin/tools"

  # On Ubuntu, containing agents' commands needs the person's permission once
  # for this factoryd: it prints the command when it does.
  local setup
  if [[ "$os" == Linux ]] && setup="$("$dir/bin/factoryd" sandboxed --apparmor-setup 2>/dev/null)" && [[ -n "$setup" ]]; then
    local contained=false answer=""
    if [[ -r /dev/tty ]]; then
      read -r -p "Claktory keeps agents' commands contained. Ubuntu needs your permission once for that: allow it now? [Y/n] " answer </dev/tty >&2 || answer=n
      if [[ ! "$answer" =~ ^[Nn] ]] && sh -c "$setup" </dev/tty >&2 && "$dir/bin/factoryd" sandboxed --probe >/dev/null 2>&1; then
        contained=true
      fi
    fi
    $contained || say "Agents' commands on this computer aren't contained until you allow it. Settings → Security in Claktory shows how."
  fi

  # A computer joining again gets a new key: the old worker stops first.
  local label=com.claktory.worker plist="$HOME/Library/LaunchAgents/com.claktory.worker.plist" unit="$HOME/.config/systemd/user/claktory-worker.service"
  if [[ "$os" == Darwin ]]; then
    launchctl bootout "gui/$(id -u)/$label" 2>/dev/null || true
  else
    systemctl --user stop claktory-worker.service 2>/dev/null || true
  fi
  say "Joining your Claktory"
  local joined status=0
  joined="$(printf '%s\n' "$code" | "$dir/bin/factoryd" worker --join 2>"$work/join.err")" || status=$?
  code=""
  if ((status != 0)); then
    local why
    why="$({ grep -v '^$' "$work/join.err" || true; } | grep -v ' INFO \| DEBUG ' | tail -n 1)"
    stop join_failed 1 "${why:-Joining your Claktory stopped ($status).}"
  fi

  local path="$dir/bin/tools:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
  if [[ "$os" == Darwin ]]; then
    path="$dir/bin/tools:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    mkdir -p "$(dirname "$plist")"
    cat >"$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key><array><string>$dir/bin/factoryd</string><string>worker</string></array>
  <key>EnvironmentVariables</key><dict><key>PATH</key><string>$path</string></dict>
  <key>WorkingDirectory</key><string>$dir</string>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>10</integer>
  <key>StandardOutPath</key><string>$dir/worker.log</string>
  <key>StandardErrorPath</key><string>$dir/worker.log</string>
</dict>
</plist>
EOF
    launchctl enable "gui/$(id -u)/$label" 2>/dev/null || true
    launchctl bootstrap "gui/$(id -u)" "$plist" 2>"$work/launchctl.err" ||
      stop not_running 4 "This computer joined, but its worker didn't start: $(tail -n 1 "$work/launchctl.err"). Sign in to this Mac's desktop once, then run the line again."
  else
    mkdir -p "$(dirname "$unit")"
    cat >"$unit" <<EOF
[Unit]
Description=Claktory worker: runs a Claktory's agents placed on this computer
After=network-online.target

[Service]
ExecStart=$dir/bin/factoryd worker
Environment=PATH=$path
WorkingDirectory=$dir
Restart=always
RestartSec=10

[Install]
WantedBy=default.target
EOF
    systemctl --user daemon-reload
    systemctl --user enable claktory-worker.service >/dev/null 2>&1
    systemctl --user restart claktory-worker.service ||
      stop not_running 4 "This computer joined, but its worker didn't start: see  journalctl --user -u claktory-worker"
    # Without lingering, systemd stops the user's services when they log out.
    [[ "$(loginctl show-user "$(id -un)" -p Linger --value 2>/dev/null)" == yes ]] ||
      loginctl enable-linger "$(id -un)" 2>/dev/null ||
      say "The worker stops when you log out until lingering is on for you: sudo loginctl enable-linger $(id -un)"
  fi
  local _ running=false
  for _ in $(seq 20); do
    sleep 0.5
    if [[ "$os" == Darwin ]]; then
      launchctl print "gui/$(id -u)/$label" 2>/dev/null | grep -q 'state = running' && running=true
    else
      systemctl --user is-active --quiet claktory-worker.service && running=true
    fi
    $running && break
  done
  $running || stop not_running 4 "This computer joined, but its worker isn't running. Its log: $([[ "$os" == Darwin ]] && echo "$dir/worker.log" || echo "journalctl --user -u claktory-worker")"
  say "${joined:-Joined.}"
  say "The worker keeps running here, and starts again with the computer."
}

# Only once the whole script has arrived, when it's piped into bash.
main "$@"
