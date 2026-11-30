#!/usr/bin/env bash
# Checks that nothing Claktory ships depends on a crate with a known
# vulnerability, before a release is built or published (scripts/release.sh
# and scripts/publish.sh run it and stop on any finding). It reads every
# Cargo.lock that ships, with cargo-deny's advisories check against the
# RustSec advisory database, fetched fresh each time: any vulnerability or
# yanked crate fails it, and so does a crate our own crates depend on
# directly that is no longer maintained (one further down only warns).
#
#   scripts/check-deps.sh [SRC | --rev REV] [--offline]
#                               SRC, a source folder, defaults to this checkout;
#                               --rev checks commit REV's files, exported
#
# deny.toml's [advisories] ignore is the allow-list: one entry per advisory,
# { id = "RUSTSEC-…", reason = "…" }, whose reason says why Claktory isn't
# affected or what the fix waits on, and ends with "until YYYY-MM-DD". An
# entry without a reason or a date, or whose date has passed, fails the
# check, so every exception is looked at again.
#
# --offline uses the advisory database as last fetched, for a release made
# without the network on purpose; it says so. Without it, a database that
# can't be fetched fails the check.
#
# Needs cargo-deny at exactly CARGO_DENY_VERSION, so a new one can't quietly
# change what passes: cargo install cargo-deny --locked --version <it>.
set -euo pipefail

CARGO_DENY_VERSION=0.20.2
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT" OFFLINE=false REV=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --offline) OFFLINE=true; shift ;;
    --rev) REV="${2:?--rev needs a commit}"; shift 2 ;;
    -*) echo "usage: scripts/check-deps.sh [SRC | --rev REV] [--offline]" >&2; exit 2 ;;
    *) SRC="$(cd "$1" && pwd)"; shift ;;
  esac
done
if [[ -n "$REV" ]]; then
  SRC="$(mktemp -d "${TMPDIR:-/tmp}/check-deps.XXXXXX")"
  trap 'rm -rf "$SRC"' EXIT
  git -C "$ROOT" archive "$REV" | tar -x -C "$SRC"
fi

# The locks of what ships: the backend and the servers, the app's Rust
# library, and Claktory's own apps.
SHIPPED=(Cargo.lock app/rust/Cargo.lock apps/calendar/Cargo.lock apps/charts/Cargo.lock apps/telegram/Cargo.lock apps/member/Cargo.lock apps/org/Cargo.lock)
# Built only by claktory-apps' tests, never shipped.
NOT_SHIPPED=(crates/claktory-apps/tests/guest/Cargo.lock)

have="$(cargo deny --version 2>/dev/null | awk '{print $2}')" || true
if [[ "$have" != "$CARGO_DENY_VERSION" ]]; then
  echo "check-deps: needs cargo-deny $CARGO_DENY_VERSION, found ${have:-none}: cargo install cargo-deny --locked --version $CARGO_DENY_VERSION" >&2
  exit 1
fi

CONFIG="$SRC/deny.toml"
[[ -f "$CONFIG" ]] || { echo "check-deps: no deny.toml in $SRC" >&2; exit 1; }

# A lock that's in neither list is a new thing that may ship: it has to be
# put in one of them first.
unlisted=()
while IFS= read -r lock; do
  lock="${lock#./}"
  known=false
  for listed in "${SHIPPED[@]}" "${NOT_SHIPPED[@]}"; do [[ "$lock" == "$listed" ]] && known=true; done
  $known || unlisted+=("$lock")
done < <(cd "$SRC" && find . -name Cargo.lock -not -path './target/*' -not -path '*/target/*' -not -path './vendor/*' -not -path './.git/*' | sort)
if [[ ${#unlisted[@]} -gt 0 ]]; then
  echo "check-deps: Cargo.lock files it doesn't know: ${unlisted[*]}. Add each to SHIPPED or NOT_SHIPPED in scripts/check-deps.sh." >&2
  exit 1
fi

python3 - "$CONFIG" <<'PY'
import datetime, re, sys, tomllib
config = tomllib.load(open(sys.argv[1], "rb"))
today = datetime.date.today()
bad = []
for entry in config.get("advisories", {}).get("ignore", []):
    if not isinstance(entry, dict) or not entry.get("id") or not entry.get("reason"):
        bad.append(f"{entry!r}: needs an id and a reason")
        continue
    match = re.search(r"until (\d{4}-\d{2}-\d{2})\.?$", entry["reason"].strip())
    if not match:
        bad.append(f"{entry['id']}: its reason doesn't end with \"until YYYY-MM-DD\"")
    elif datetime.date.fromisoformat(match.group(1)) < today:
        bad.append(f"{entry['id']}: allowed until {match.group(1)}, which has passed")
if bad:
    print("check-deps: deny.toml's allow-list:", *bad, sep="\n  ", file=sys.stderr)
    sys.exit(1)
PY

fetch=()
if $OFFLINE; then
  fetch=(--offline)
  echo "check-deps: OFFLINE: using the advisory database as last fetched, not today's" >&2
fi

failed=()
for lock in "${SHIPPED[@]}"; do
  manifest="$SRC/$(dirname "$lock")/Cargo.toml"
  echo "check-deps: $lock"
  if ! cargo deny --manifest-path "$manifest" --config "$CONFIG" --locked ${fetch[@]+"${fetch[@]}"} check advisories; then
    failed+=("$lock")
  fi
done
if [[ ${#failed[@]} -gt 0 ]]; then
  echo "check-deps: known advisories in ${failed[*]} (above): update the crate, or allow it in deny.toml with a reason and a date" >&2
  exit 1
fi
echo "check-deps: no known advisories in what ships"
