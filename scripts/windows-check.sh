#!/usr/bin/env bash
# Checks that a commit builds on Windows, on the Windows lab machine, before
# it lands: `cargo check` of the backend's crates, tests and all, from the
# commit's `git archive`. Nothing is installed or run there but cargo.
#
#   scripts/windows-check.sh [--rev REV] [-- CARGO ARGS…]
#
# REV is HEAD unless given. Without cargo arguments it runs
#   cargo check -p factoryd -p factory-agent -p claktory-apps --all-targets
# and with them, `cargo` with those instead (`-- test -p factory-agent
# --lib own_files`, say). It exits as cargo did; its output is cargo's.
#
#   SSH_KEY                       an ssh key of an account there (a file)
#   CLAKTORY_WINDOWS_HOST         the machine (required)
#   CLAKTORY_WINDOWS_USER         the account (required)
#   CLAKTORY_WINDOWS_KNOWN_HOSTS  its host key (~/.ssh/known_hosts)
#   CLAKTORY_WINDOWS_CHECK_ROOT   the folder there for checks (C:\build\release\check)
#   CLAKTORY_WINDOWS_CARGO        the account's Rust there: the folder holding
#                                 its cargo and rustup (C:\build\release, the
#                                 build account's, scripts/build-windows.sh --setup)
#
# Each check unpacks into a folder of its own and removes it after; the
# build output stays (its `target` folder), so the next check rebuilds only
# Claktory's own crates. Two checks at once wait for each other there.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
HOST="${CLAKTORY_WINDOWS_HOST:-}"
USER_NAME="${CLAKTORY_WINDOWS_USER:-}"
KNOWN="${CLAKTORY_WINDOWS_KNOWN_HOSTS:-$HOME/.ssh/known_hosts}"
CHECK_ROOT="${CLAKTORY_WINDOWS_CHECK_ROOT:-C:\build\release\check}"
CARGO_ROOT="${CLAKTORY_WINDOWS_CARGO:-C:\build\release}"
REV=HEAD

usage() { sed -n '6,11p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }
while (($#)); do
  case "$1" in
    --rev) REV="${2:?}"; shift 2 ;;
    --) shift; break ;;
    -h | --help) usage ;;
    *) usage ;;
  esac
done
CARGO_ARGS=("$@")
((${#CARGO_ARGS[@]})) || CARGO_ARGS=(check -p factoryd -p factory-agent -p claktory-apps --all-targets)

[[ -n "${SSH_KEY:-}" && -f "$SSH_KEY" ]] || { echo "SSH_KEY must name an ssh key of an account on the Windows machine" >&2; exit 2; }
[[ -n "$HOST" && -n "$USER_NAME" ]] || { echo "CLAKTORY_WINDOWS_HOST and CLAKTORY_WINDOWS_USER must name the Windows machine and an account there" >&2; exit 2; }
[[ "$HOST" =~ ^[A-Za-z0-9.:-]+$ && "$USER_NAME" =~ ^[A-Za-z0-9._-]+$ ]] || { echo "CLAKTORY_WINDOWS_HOST or CLAKTORY_WINDOWS_USER isn't a plain name" >&2; exit 2; }
for folder in "$CHECK_ROOT" "$CARGO_ROOT"; do
  [[ "$folder" =~ ^[A-Za-z]:[A-Za-z0-9._\\-]+$ ]] || { echo "$folder isn't a plain folder" >&2; exit 2; }
done
# Cargo's arguments go into a command line there, as they are.
for arg in "${CARGO_ARGS[@]}"; do
  [[ "$arg" =~ ^[A-Za-z0-9._:=/,+@-]+$ ]] || { echo "cargo argument $arg isn't plain enough to send" >&2; exit 2; }
done

SSH=(ssh -i "$SSH_KEY" -o BatchMode=yes -o ConnectTimeout=20 -o ServerAliveInterval=30 -o ServerAliveCountMax=6 -o LogLevel=ERROR -o "UserKnownHostsFile=$KNOWN" "$USER_NAME@$HOST")
SCP=(scp -q -i "$SSH_KEY" -o BatchMode=yes -o ServerAliveInterval=30 -o ServerAliveCountMax=6 -o LogLevel=ERROR -o "UserKnownHostsFile=$KNOWN")

COMMIT="$(git -C "$ROOT" rev-parse --verify "$REV^{commit}")"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)-${COMMIT:0:12}-$$"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/claktory-windows-check.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

git -C "$ROOT" archive --format=tar.gz -o "$WORK/source.tar.gz" "$COMMIT"
SRC="$CHECK_ROOT\\src\\$STAMP"
# PowerShell there, from text (the account's shell may be cmd or PowerShell).
remote_ps() {
  local encoded
  encoded="$(iconv -f UTF-8 -t UTF-16LE | base64 | tr -d '\n')"
  "${SSH[@]}" "powershell -NoProfile -NonInteractive -EncodedCommand $encoded"
}
printf "New-Item -ItemType Directory -Force '%s', '%s' | Out-Null\n" "$CHECK_ROOT\\in" "$SRC" | remote_ps >/dev/null
"${SCP[@]}" "$WORK/source.tar.gz" "$USER_NAME@$HOST:${CHECK_ROOT//\\//}/in/$STAMP.tar.gz"

quoted=" ${CARGO_ARGS[*]}"
echo "checking $COMMIT on $USER_NAME@$HOST: cargo$quoted" >&2
# Unpacked with today's times (-m), never the commit's: cargo decides what
# to rebuild by them, and a commit older than the last check would look
# built already.
script=$(cat <<PS
\$ErrorActionPreference = 'Stop'
\$ProgressPreference = 'SilentlyContinue'
\$system = [Environment]::GetFolderPath('System')
\$env:CARGO_HOME = '$CARGO_ROOT\\cargo'
\$env:RUSTUP_HOME = '$CARGO_ROOT\\rustup'
\$env:CARGO_TARGET_DIR = '$CHECK_ROOT\\target'
New-Item -ItemType Directory -Force '$CHECK_ROOT\\tmp' | Out-Null
\$env:TEMP = '$CHECK_ROOT\\tmp'; \$env:TMP = '$CHECK_ROOT\\tmp'
\$env:Path = @('$CARGO_ROOT\\cargo\\bin', "\$env:ProgramFiles\\Git\\cmd", \$system, [Environment]::GetFolderPath('Windows')) -join ';'
# Crates built from C sources with CMake (libopus for factoryd's audio):
# Visual Studio's own, as the release build uses.
\$vswhere = "\${env:ProgramFiles(x86)}\\Microsoft Visual Studio\\Installer\\vswhere.exe"
\$vs = & \$vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
\$cmake = Join-Path \$vs 'Common7\\IDE\\CommonExtensions\\Microsoft\\CMake\\CMake\\bin\\cmake.exe'
if (Test-Path \$cmake) { \$env:CMAKE = \$cmake }
& "\$system\\tar.exe" -xmzf '$CHECK_ROOT\\in\\$STAMP.tar.gz' -C '$SRC'
if (\$LASTEXITCODE -ne 0) { Write-Output 'the source did not unpack'; exit 1 }
Remove-Item -Force '$CHECK_ROOT\\in\\$STAMP.tar.gz'
Set-Location '$SRC'
# Through cmd, so cargo's own words come as they are, not as PowerShell's
# errors.
& "\$system\\cmd.exe" /d /c "cargo$quoted 2>&1"
\$code = \$LASTEXITCODE
Set-Location '$CHECK_ROOT'
& "\$system\\cmd.exe" /d /c rmdir /s /q '$SRC'
exit \$code
PS
)
set +e
printf '%s' "$script" | remote_ps 2>&1 | tr -d '\r' | grep -v -e '^#< CLIXML' -e '^<Objs '
code=${PIPESTATUS[1]}
set -e
if ((code == 0)); then echo "$COMMIT builds on Windows" >&2; else echo "$COMMIT: cargo failed on Windows ($code)" >&2; fi
exit "$code"
