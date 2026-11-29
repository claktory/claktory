#!/usr/bin/env bash
# Builds a release's Linux binaries ahead of scripts/publish.sh, so the
# publish itself doesn't wait for them: factoryd, claktory-apps and
# claktory-speech for each arch, with ripgrep and jq, exactly as
# publish.sh's own loop builds them (from an export of COMMIT, nothing
# kept from earlier builds, x86_64 on FACTORY_X86_HOST). publish.sh takes
# them with FACTORY_LINUX_PREBUILT=DIR only when DIR/linux-ARCH/built-for
# names the release's source, backend version and channel.
#
#   scripts/prebuild-linux.sh COMMIT VERSION MANIFEST_URL DIR [ARCH...]
#
# COMMIT: the release's source (its `source` file); VERSION: its backend
# version; MANIFEST_URL: the channel publish.sh stamps
# (https://github.com/claktory/claktory/releases/latest/download/latest.json).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
usage="usage: scripts/prebuild-linux.sh COMMIT VERSION MANIFEST_URL DIR [ARCH...]"
commit="$(git -C "$ROOT" rev-parse "${1:?$usage}^{commit}")" version="${2:?$usage}" url="${3:?$usage}" out="${4:?$usage}"
shift 4
archs=("$@")
[[ ${#archs[@]} -gt 0 ]] || archs=(x86_64 aarch64)
git -C "$ROOT" merge-base --is-ancestor "$commit" main || { echo "$commit isn't on main" >&2; exit 1; }
case "$out" in /private/*) ;; *) echo "DIR must be under /private (the container engine's VM shares it)" >&2; exit 2 ;; esac

work="$out/src"
rm -rf "$out"
(umask 077 && mkdir -p "$work")
git -C "$ROOT" archive --format=tar "$commit" | tar -x -m -C "$work"
(umask 077 && mkdir -m 700 "$work/target")

export FACTORY_LINUX_FRESH=1 FACTORY_LINUX_RUN="prebuild-$$-$(date +%s)"
cleanup() {
  local engine=podman
  command -v podman >/dev/null || engine=docker
  for arch in x86_64 aarch64; do "$engine" volume rm -f "factory-linux-run-$FACTORY_LINUX_RUN-target-$arch" >/dev/null 2>&1 || true; done
  "$engine" volume rm -f "factory-linux-run-$FACTORY_LINUX_RUN-cargo" >/dev/null 2>&1 || true
  if [[ -n "${FACTORY_X86_HOST:-}" ]]; then
    # In a subshell: sourcing lib.sh under set -e here would end a finished
    # build with a failure.
    (
      # shellcheck source=lib.sh
      source "$ROOT/scripts/lib.sh"
      x86_ssh "podman volume rm -f factory-linux-run-$FACTORY_LINUX_RUN-target-x86_64 factory-linux-run-$FACTORY_LINUX_RUN-cargo" </dev/null
    ) >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

for arch in "${archs[@]}"; do
  build="$out/linux-$arch"
  mkdir -p "$build/tools"
  FACTORY_LINUX_SRC="$work" FACTORY_VERSION="$version" FACTORY_UPDATE_URL="$url" "$ROOT/scripts/build-linux.sh" "$arch" "$build/factoryd"
  FACTORY_LINUX_SRC="$work" "$ROOT/scripts/build-linux.sh" "$arch" "$build/claktory-apps" claktory-apps
  FACTORY_LINUX_SRC="$work" "$ROOT/scripts/build-linux.sh" "$arch" "$build/claktory-speech" claktory-speech
  "$work/scripts/build-rg.sh" linux "$arch" "$build/tools/rg"
  "$work/scripts/build-jq.sh" linux "$arch" "$build/tools/jq"
  echo "$commit $version $url" >"$build/built-for"
  echo "built linux-$arch for $commit ($version, $url)"
done
rm -rf "$work"
