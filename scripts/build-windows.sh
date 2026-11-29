#!/usr/bin/env bash
# Builds a Windows release of Claktory on the Windows build machine and
# brings it back: the update channel's tarball and the installer, each
# checked by SHA-256 against what the build printed, and every program in
# them checked to run on a fresh Windows (scripts/windows/check-windows-imports.py).
#
#   scripts/build-windows.sh [--rev REV] [--version vX.Y.Z] [--flavor real|dev|debug]
#                            [--update-url URL] [--apps DIR] OUT
#   scripts/build-windows.sh --setup     the build account's toolchains, once
#
# The build runs over ssh as the build account, from REV's `git archive`
# (HEAD unless given), never from a checkout there: the machine checks the
# archive's files are REV's, blob by blob, before it builds anything.
# scripts/windows/build-release.ps1, from REV too, does the building; its
# header says what it pins.
#
#   --version   the version stamped in (the changelog's newest by default)
#   --flavor    real (the default) is Claktory; dev and debug are Claktory Dev
#   --update-url  the update channel stamped into the backend (as
#               scripts/release.sh's FACTORY_UPDATE_URL); none by default
#   --apps DIR  Claktory's own apps (.clapp files) to carry
#
#   SSH_KEY                   the build account's ssh key (a file)
#   CLAKTORY_WINDOWS_HOST     the build machine (required)
#   CLAKTORY_WINDOWS_USER     its build account (required)
#   CLAKTORY_WINDOWS_KNOWN_HOSTS  its host key (~/.ssh/known_hosts)
#   CLAKTORY_WINDOWS_ROOT     the build account's folder there (C:\build\release)
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
HOST="${CLAKTORY_WINDOWS_HOST:-}"
USER_NAME="${CLAKTORY_WINDOWS_USER:-}"
KNOWN="${CLAKTORY_WINDOWS_KNOWN_HOSTS:-$HOME/.ssh/known_hosts}"
REV=HEAD VERSION="" FLAVOR=real UPDATE_URL="" APPS="" OUT="" SETUP=false

usage() { sed -n '7,9p' "$0" | sed 's/^# //' >&2; exit 2; }
while (($#)); do
  case "$1" in
    --rev) REV="${2:?}"; shift 2 ;;
    --version) VERSION="${2:?}"; shift 2 ;;
    --flavor) FLAVOR="${2:?}"; shift 2 ;;
    --update-url) UPDATE_URL="${2:?}"; shift 2 ;;
    --apps) APPS="${2:?}"; shift 2 ;;
    --setup) SETUP=true; shift ;;
    -h | --help) usage ;;
    -*) usage ;;
    *) [[ -z "$OUT" ]] || usage; OUT="$1"; shift ;;
  esac
done
[[ -n "${SSH_KEY:-}" && -f "$SSH_KEY" ]] || { echo "SSH_KEY must name the build account's ssh key" >&2; exit 2; }
case "$FLAVOR" in real | dev | debug) ;; *) usage ;; esac
[[ -n "$HOST" && -n "$USER_NAME" ]] || { echo "CLAKTORY_WINDOWS_HOST and CLAKTORY_WINDOWS_USER must name the build machine and its build account" >&2; exit 2; }
# Everything here goes into PowerShell's text there, single-quoted.
[[ -z "$UPDATE_URL" || "$UPDATE_URL" =~ ^(https|file)://[A-Za-z0-9._~:/%-]+$ ]] || { echo "--update-url $UPDATE_URL isn't an https:// or file:// address" >&2; exit 2; }
[[ "$HOST" =~ ^[A-Za-z0-9.:-]+$ && "$USER_NAME" =~ ^[A-Za-z0-9._-]+$ ]] || { echo "CLAKTORY_WINDOWS_HOST or CLAKTORY_WINDOWS_USER isn't a plain name" >&2; exit 2; }
[[ "${CLAKTORY_WINDOWS_ROOT:-C:\build\release}" =~ ^[A-Za-z]:[A-Za-z0-9._\\-]+$ ]] || { echo "CLAKTORY_WINDOWS_ROOT isn't a plain folder" >&2; exit 2; }

SSH=(ssh -i "$SSH_KEY" -o BatchMode=yes -o ConnectTimeout=20 -o ServerAliveInterval=30 -o ServerAliveCountMax=6 -o LogLevel=ERROR -o "UserKnownHostsFile=$KNOWN" "$USER_NAME@$HOST")
SCP=(scp -q -i "$SSH_KEY" -o BatchMode=yes -o ServerAliveInterval=30 -o ServerAliveCountMax=6 -o LogLevel=ERROR -o "UserKnownHostsFile=$KNOWN")
WIN_ROOT="${CLAKTORY_WINDOWS_ROOT:-C:\build\release}"

# Runs PowerShell there, from text on stdin (the build account can't run
# script files by path where scripts are restricted).
remote_ps() {
  local encoded
  encoded="$(iconv -f UTF-8 -t UTF-16LE | base64 | tr -d '\n')"
  "${SSH[@]}" "powershell -NoProfile -NonInteractive -EncodedCommand $encoded"
}

COMMIT="$(git -C "$ROOT" rev-parse --verify "$REV^{commit}")"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)-${COMMIT:0:12}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/claktory-windows.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

# This commit's build script and pins, sent ahead of its archive.
git -C "$ROOT" show "$COMMIT:scripts/windows/build-release.ps1" >"$WORK/build-release.ps1"
git -C "$ROOT" show "$COMMIT:scripts/toolchain.pins" >"$WORK/toolchain.pins"
IN="$WIN_ROOT\\in\\$STAMP"
"${SSH[@]}" "cmd /c mkdir $IN" >/dev/null
"${SCP[@]}" "$WORK/build-release.ps1" "$WORK/toolchain.pins" "$USER_NAME@$HOST:${IN//\\//}/"

# The script runs from the text of the copy just sent, by its full path,
# so nothing on the machine's PATH or in a profile is read first.
run_script() {
  printf '& ([scriptblock]::Create([IO.File]::ReadAllText(%s))) -In %s -Root %s %s\nexit $LASTEXITCODE\n' "'$IN\\build-release.ps1'" "'$IN'" "'$WIN_ROOT'" "$*" | remote_ps
}

if $SETUP; then
  run_script -Setup
  exit
fi

[[ -n "$OUT" ]] || usage
if [[ -z "$VERSION" ]]; then
  VERSION="$(git -C "$ROOT" show "$COMMIT:docs/CHANGELOG.md" | sed -n 's/^## \(v[0-9][0-9.]*\)$/\1/p' | head -1)"
fi
[[ "$VERSION" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "no version: give --version vX.Y.Z" >&2; exit 2; }

echo "building $VERSION ($FLAVOR) from $COMMIT on $USER_NAME@$HOST" >&2
git -C "$ROOT" archive --format=tar -o "$WORK/source.tar" "$COMMIT"
# What the archive must unpack to: each file's blob and path (Windows keeps
# no modes, and makes no links, so those are left out), in byte order.
git -C "$ROOT" ls-tree -r "$COMMIT" | awk -F'\t' '$1 !~ /^120000 / { split($1, f, " "); print f[3] " " $2 }' | LC_ALL=C sort >"$WORK/files.txt"
git -C "$ROOT" ls-tree -r "$COMMIT" | awk -F'\t' '$1 ~ /^120000 / { print $2 }' >"$WORK/links.txt"
FILES_SHA="$(shasum -a 256 "$WORK/files.txt" | cut -d' ' -f1)"
# ripgrep from its crate, pinned as scripts/build-rg.sh pins it.
RG_VERSION="$(git -C "$ROOT" show "$COMMIT:scripts/build-rg.sh" | sed -n 's/^RG_VERSION=//p')"
RG_SHA="$(git -C "$ROOT" show "$COMMIT:scripts/build-rg.sh" | sed -n 's/^RG_CRATE_SHA256=//p')"
curl -fsSL -o "$WORK/ripgrep.crate" "https://static.crates.io/crates/ripgrep/ripgrep-$RG_VERSION.crate"
[[ "$(shasum -a 256 "$WORK/ripgrep.crate" | cut -d' ' -f1)" == "$RG_SHA" ]] || { echo "ripgrep-$RG_VERSION.crate isn't the pinned $RG_SHA" >&2; exit 1; }
"${SCP[@]}" "$WORK/source.tar" "$WORK/files.txt" "$WORK/links.txt" "$WORK/ripgrep.crate" "$USER_NAME@$HOST:${IN//\\//}/"
if [[ -n "$APPS" ]]; then
  "${SCP[@]}" -r "$APPS" "$USER_NAME@$HOST:${IN//\\//}/apps"
fi

args="-Stamp '$STAMP' -Files '$FILES_SHA' -Version '$VERSION' -Flavor '$FLAVOR'"
[[ -z "$UPDATE_URL" ]] || args+=" -UpdateUrl '$UPDATE_URL'"
mkdir -p "$OUT"
rm -f "$OUT/SHA256SUMS" "$OUT/source" "$OUT/update-url"
LOG="$OUT/build-$STAMP.log"
if ! run_script "$args" 2>&1 | tr -d '\r' | tee "$LOG" >&2; then
  echo "the build failed; its log: $LOG" >&2
  exit 1
fi
grep -q '^== built$' "$LOG" || { echo "the build didn't finish; its log: $LOG" >&2; exit 1; }

# What it made, checked against the hashes it printed.
while read -r _ sha name; do
  [[ "$name" =~ ^[A-Za-z0-9._-]+$ && "$name" != .* && "$sha" =~ ^[0-9a-f]{64}$ ]] || { echo "the build named an output that can't be one: $sha $name" >&2; exit 1; }
  "${SCP[@]}" "$USER_NAME@$HOST:${WIN_ROOT//\\//}/out/$STAMP/$name" "$OUT/$name"
  got="$(shasum -a 256 "$OUT/$name" | cut -d' ' -f1)"
  [[ "$got" == "$sha" ]] || { echo "$name came back as $got, not the $sha the build printed" >&2; exit 1; }
  echo "$sha  $name" >>"$OUT/SHA256SUMS"
done < <(grep '^SHA256 ' "$LOG")

TARBALL="$OUT/factory-$VERSION-windows-x86_64.tar.gz"
[[ -f "$TARBALL" ]] || { echo "no $TARBALL came back" >&2; exit 1; }
mkdir -p "$WORK/release"
# Claktory's own programs (and rg, jq) must run on a fresh Windows. Git for
# Windows, pinned by its SHA-256, is its own tree, whose programs find their
# DLLs through the PATH Git Bash sets, so it's left out.
tar -xzf "$TARBALL" -C "$WORK/release" --exclude './tools/git-*'
python3 "$ROOT/scripts/windows/check-windows-imports.py" "$WORK/release"
# This build's folders there go, now that what it made is here. A failed
# build's stay, for a look; the build script keeps only the newest few.
"${SSH[@]}" "cmd /d /c rmdir /s /q \"$IN\" & rmdir /s /q \"$WIN_ROOT\\src\\$STAMP\" & rmdir /s /q \"$WIN_ROOT\\src\\$STAMP-ripgrep\" & rmdir /s /q \"$WIN_ROOT\\out\\$STAMP\"" >/dev/null 2>&1 || true
printf '%s\n' "$COMMIT" >"$OUT/source"
printf '%s\n' "$UPDATE_URL" >"$OUT/update-url"
echo "built $VERSION for Windows from $COMMIT in $OUT" >&2
