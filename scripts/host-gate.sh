#!/usr/bin/env bash
# What a host's Claktories can reach (interface 10 M10-1), on a
# real Linux host, under one runtime per run: rootful Docker (as a user in
# the docker group) or rootless Podman (as its own user). It runs the
# factoryd test host_gate::, whose host worker uses the runtime as a
# release finds it, then keeps the receipts in --out.
#
#   scripts/host-gate.sh docker|podman --out DIR --org-tip SHA \
#     --image FILE --image-id sha256:… --seccomp FILE \
#     --private 10.99.0.4/24 --resolver IP --name NAME \
#     --internet IP:PORT --metadata 169.254.169.254:80 \
#     --public IP:PORT --outside IP:PORT \
#     --v6 '[ADDR]:PORT' --v6-internet '[ADDR]:PORT' \
#     --v6-later 'COMMAND' --v6-later-target '[ADDR]:PORT' \
#     --restart 'sudo systemctl restart docker' \
#     [--test-binary FILE] [--source-tip SHA] [--clean]
#
# --org-tip: the organization branch's commit the run is for (one with
#   slice 11b), written to the receipt; when the tests are built here, this
#   checkout's HEAD must contain it.
# --image, --image-id: the release's image archive (with nftables), built
#   from that tip, and its id. --seccomp: Claktory's seccomp profile;
#   refused unless it's the pinned one.
# --private: the host's private address and prefix, where its Claktories
#   publish their ports (an address this host has). --resolver: the one
#   resolver they may ask; --name: a name it answers.
# Every target is an inert listener the topology provides; there's no
#   default, and the test checks the host reaches each before a row counts:
# --internet, --v6-internet: on the internet, which a Claktory reaches.
# --metadata, --public, --outside, --v6: which it doesn't: the metadata
#   address on a dummy interface; the host's public address on a port bound
#   to 0.0.0.0; a private address outside the directory; an IPv6 address on
#   the host's network, listening on [::].
# --v6-later: a command adding an address in the host's own global /64,
#   with a listener on [::], which the test runs once a Claktory's rules are
#   in place; --v6-later-target: that listener, which it doesn't reach
#   either.
# --no-v6 REASON: instead of the four IPv6 settings, on a host without
#   IPv6; the reason goes in the receipt, and the IPv6 rows don't pass.
# --restart: the command that restarts the runtime (rootless Podman:
#   'podman system migrate'); left out, the restart rows don't pass.
# --test-binary: the factoryd tests already built for the tip
#   (`cargo test -p factoryd --test all --no-run`); without it, they're
#   built here from this checkout.
# --source-tip: the commit this script's tree was exported from, when it
#   runs outside a git checkout; written to the receipt beside this
#   script's own sha256.
# --clean: afterwards, whatever happened, removes what this run made and
#   nothing else: the containers and volumes in its inventory
#   (inventory.txt, written as each is made) and the containers labelled
#   claktory.gate=<run>; teardown.txt says what went and what's left.
#
# Exit: 0 every row as wanted, 1 a row wasn't, 2 usage or setup. A row
# that can't apply on the host (the IPv6 rows where a Claktory's namespace
# has no IPv6 at all, shown so by its own row) is "pass": null, not
# applicable: neither passed nor failed.
set -euo pipefail

die() { echo "host-gate: $*" >&2; exit 2; }

[[ $# -ge 1 ]] || die "usage: scripts/host-gate.sh docker|podman --out DIR …"
runtime="$1"; shift
[[ "$runtime" == docker || "$runtime" == podman ]] || die "the runtime is docker or podman"

out="" org_tip="" image="" image_id="" seccomp="" private="" resolver="" name="" internet="" metadata="" public="" outside=""
v6="" v6_internet="" v6_later="" v6_later_target="" no_v6="" restart="" binary="" source_tip="" clean=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --clean) clean=1; shift; continue ;;
  esac
  [[ $# -ge 2 ]] || die "$1 needs a value"
  case "$1" in
    --out) out="$2" ;;
    --org-tip) org_tip="$2" ;;
    --image) image="$2" ;;
    --image-id) image_id="$2" ;;
    --seccomp) seccomp="$2" ;;
    --private) private="$2" ;;
    --resolver) resolver="$2" ;;
    --name) name="$2" ;;
    --internet) internet="$2" ;;
    --metadata) metadata="$2" ;;
    --public) public="$2" ;;
    --outside) outside="$2" ;;
    --v6) v6="$2" ;;
    --v6-internet) v6_internet="$2" ;;
    --v6-later) v6_later="$2" ;;
    --v6-later-target) v6_later_target="$2" ;;
    --no-v6) no_v6="$2" ;;
    --restart) restart="$2" ;;
    --test-binary) binary="$2" ;;
    --source-tip) source_tip="$2" ;;
    *) die "unknown argument $1" ;;
  esac
  shift 2
done
for flag in out org_tip image image_id seccomp private resolver name internet metadata public outside; do
  [[ -n "${!flag}" ]] || die "--${flag//_/-} is needed"
done
if [[ -n "$no_v6" ]]; then
  [[ -z "$v6$v6_internet$v6_later$v6_later_target" ]] || die "--no-v6 goes instead of the IPv6 settings, not with them"
else
  for flag in v6 v6_internet v6_later v6_later_target; do
    [[ -n "${!flag}" ]] || die "--${flag//_/-} is needed (or --no-v6 REASON, which can't pass the gate)"
  done
fi

here="$(cd "$(dirname "$0")/.." && pwd)"
[[ "$(uname -s)" == Linux ]] || die "this runs on a real Linux host"
[[ "$(id -u)" != 0 ]] || die "a host's worker never runs as root: run this as the user the worker runs as"
[[ "$org_tip" =~ ^[0-9a-f]{7,40}$ ]] || die "--org-tip is a commit's hash"
[[ -f "$image" ]] || die "no image archive at $image"
[[ "$image_id" =~ ^sha256:[0-9a-f]{64}$ ]] || die "--image-id is sha256: and 64 hex characters"
image="$(cd "$(dirname "$image")" && pwd)/$(basename "$image")"
seccomp="$(cd "$(dirname "$seccomp")" && pwd)/$(basename "$seccomp")"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
[[ ! -e "$out/inventory.txt" ]] || die "$out already holds a run; give each run its own --out"

pin="$(sed -n 's/^const SECCOMP_SHA256: &str = "\([0-9a-f]\{64\}\)";$/\1/p' "$here/crates/factoryd/src/computers/deploy.rs")"
[[ -n "$pin" ]] || die "couldn't read the seccomp pin from deploy.rs"
seccomp_sha="$(sha256sum "$seccomp" | cut -d' ' -f1)"
[[ "$seccomp_sha" == "$pin" ]] || die "$seccomp isn't the pinned profile ($seccomp_sha, not $pin)"

# The host finds Podman first: a Docker run hides it, as on a host with
# only Docker.
stubs="$out/path"
mkdir -p "$stubs"
if [[ "$runtime" == docker ]]; then
  printf '#!/bin/sh\nexit 127\n' >"$stubs/podman"
  chmod 755 "$stubs/podman"
  docker info >/dev/null 2>&1 || die "docker doesn't answer this user: add it to the docker group"
  apparmor="off"
  if [[ "$(cat /sys/module/apparmor/parameters/enabled 2>/dev/null)" == Y ]]; then
    # As the host reads it: exactly one profile named claktory-member, in
    # enforce mode, from the policy tree anyone may read.
    loaded=0
    for profile in /sys/kernel/security/apparmor/policy/profiles/*/; do
      [[ "$(cat "$profile/name" 2>/dev/null)" == claktory-member ]] || continue
      [[ "$(cat "$profile/mode" 2>/dev/null)" == enforce ]] || die "Claktory's profile (claktory-member) is loaded but not enforced"
      loaded=$((loaded + 1))
    done
    [[ "$loaded" == 1 ]] || die "AppArmor is on and Claktory's profile (claktory-member) isn't loaded once ($loaded found)"
    apparmor="on, claktory-member loaded once, mode enforce (read from the policy tree)"
  fi
else
  [[ "$(podman info --format '{{.Host.Security.Rootless}}' 2>/dev/null)" == true ]] || die "podman isn't rootless for this user"
  apparmor="not used (rootless Podman)"
fi
export PATH="$stubs:$PATH"
command -v ip >/dev/null || die "ip (iproute2) isn't installed"

commit="$(git -C "$here" rev-parse HEAD 2>/dev/null || echo unknown)"
if dirty="$(git -C "$here" status --porcelain 2>/dev/null)"; then
  checkout=1
  dirty="${dirty%%$'\n'*}"
else
  checkout=0
  dirty=""
fi
if [[ -z "$binary" ]]; then
  [[ "$checkout" == 1 ]] || die "this isn't a git checkout, so the tests can't be built from a commit here: give --test-binary"
  git -C "$here" merge-base --is-ancestor "$org_tip" HEAD 2>/dev/null \
    || die "this checkout's HEAD ($commit) doesn't contain the org tip $org_tip"
  [[ -z "$dirty" ]] || die "this checkout has uncommitted changes; the tests are built from a commit"
  command -v cargo >/dev/null || die "no --test-binary and no cargo to build one"
  binary="$(cd "$here" && cargo test -p factoryd --test all --no-run --message-format=json 2>/dev/null \
    | sed -n 's/.*"executable":"\([^"]*\/all-[0-9a-f]*\)".*/\1/p' | tail -1)"
  [[ -x "$binary" ]] || die "couldn't build the factoryd tests"
  built="built here from $commit, which contains the org tip"
else
  built="given, built elsewhere (not checked against the org tip here)"
fi
[[ -x "$binary" ]] || die "no test binary at $binary"

run="gate$(date -u +%Y%m%d%H%M%S)$(od -An -N3 -tx1 /dev/urandom | tr -d ' \n')"
inventory="$out/inventory.txt"
: >"$inventory"

teardown() {
  local kind thing left=0
  {
    echo "run $run"
    # Containers first, the last made first, then the volumes they held.
    while read -r kind thing; do
      [[ "$kind" == container && -n "$thing" ]] || continue
      "$runtime" rm -f "$thing" >/dev/null 2>&1 || true
      if "$runtime" container inspect "$thing" >/dev/null 2>&1; then echo "left: container $thing"; left=1; else echo "removed: container $thing"; fi
    done < <(tac "$inventory")
    for thing in $("$runtime" ps -aq --filter "label=claktory.gate=$run" 2>/dev/null); do
      "$runtime" rm -f "$thing" >/dev/null 2>&1 || true
      if "$runtime" container inspect "$thing" >/dev/null 2>&1; then echo "left: container $thing (label)"; left=1; else echo "removed: container $thing (label)"; fi
    done
    while read -r kind thing; do
      [[ "$kind" == volume && -n "$thing" ]] || continue
      "$runtime" volume rm -f "$thing" >/dev/null 2>&1 || true
      if "$runtime" volume inspect "$thing" >/dev/null 2>&1; then echo "left: volume $thing"; left=1; else echo "removed: volume $thing"; fi
    done <"$inventory"
    if [[ "$left" == 0 ]]; then echo "nothing of this run is left"; fi
  } >"$out/teardown.txt"
}
if [[ "$clean" == 1 ]]; then
  trap teardown EXIT
fi

if [[ "$runtime" == docker ]]; then
  version="$(docker version --format '{{.Server.Version}}' 2>/dev/null || echo unknown)"
else
  version="$(podman version --format '{{.Client.Version}}' 2>/dev/null || echo unknown)"
fi
{
  echo "host gate, $runtime $version"
  echo "run: $run"
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "host: $(uname -srvm)"
  echo "os: $(. /etc/os-release && echo "$PRETTY_NAME")"
  echo "org tip (the test binary and the image built from): $org_tip"
  echo "commit here: $commit${dirty:+ (with uncommitted changes)}"
  echo "source tip (as given): ${source_tip:-none given}"
  echo "host-gate.sh: $(sha256sum "$here/scripts/host-gate.sh" | cut -d' ' -f1)"
  echo "test binary: $(sha256sum "$binary" | cut -d' ' -f1), $built"
  factoryd_built="$(dirname "$binary")/../factoryd"
  if [[ -f "$factoryd_built" ]]; then
    echo "factoryd beside it: $(sha256sum "$factoryd_built" | cut -d' ' -f1)"
  else
    echo "factoryd beside it: none at $factoryd_built"
  fi
  echo "image: $image_id, archive $(sha256sum "$image" | cut -d' ' -f1)"
  echo "seccomp: $seccomp_sha"
  echo "apparmor: $apparmor"
  if [[ "$runtime" == docker ]]; then
    echo "docker live restore: $(docker info --format '{{.LiveRestoreEnabled}}' 2>&1)"
  fi
  if [[ -f /etc/apparmor.d/claktory-member ]]; then
    echo "apparmor profile: $(sha256sum /etc/apparmor.d/claktory-member | cut -d' ' -f1)"
  fi
  echo "topology: private $private, resolver $resolver (name $name), internet $internet, metadata $metadata, public $public, outside $outside"
  if [[ -n "$no_v6" ]]; then
    echo "ipv6: none, because $no_v6 (the IPv6 rows don't pass)"
  else
    echo "ipv6: internet $v6_internet, on the host $v6, added later $v6_later_target by: $v6_later"
  fi
  if [[ -n "$restart" ]]; then
    echo "restart: $restart"
  else
    echo "restart: none given (the restart rows don't pass)"
  fi
} >"$out/receipt.txt"
ip -j addr >"$out/ip-addr.json" 2>/dev/null || true

status=0
CLAKTORY_GATE_RUNTIME="$runtime" CLAKTORY_GATE_IMAGE="$image" CLAKTORY_GATE_IMAGE_ID="$image_id" \
CLAKTORY_GATE_SECCOMP="$seccomp" CLAKTORY_GATE_PRIVATE="$private" CLAKTORY_GATE_RESOLVER="$resolver" \
CLAKTORY_GATE_NAME="$name" CLAKTORY_GATE_INTERNET="$internet" CLAKTORY_GATE_METADATA="$metadata" \
CLAKTORY_GATE_PUBLIC="$public" CLAKTORY_GATE_OUTSIDE="$outside" \
CLAKTORY_GATE_V6="$v6" CLAKTORY_GATE_V6_INTERNET="$v6_internet" CLAKTORY_GATE_V6_LATER="$v6_later" \
CLAKTORY_GATE_V6_LATER_TARGET="$v6_later_target" CLAKTORY_GATE_NO_V6="$no_v6" \
CLAKTORY_GATE_RESTART="$restart" CLAKTORY_GATE_RUN="$run" CLAKTORY_GATE_INVENTORY="$inventory" \
CLAKTORY_GATE_REPORT="$out/rows.jsonl" \
  "$binary" host_gate:: --nocapture --test-threads 1 2>&1 | tee "$out/test.log" || status=$?

# The id the host ran the image by: the signed one, or the store's own id
# for it where the store names images otherwise (Docker's containerd store).
run_image="$image_id"
if [[ -s "$out/image-local.txt" ]]; then
  run_image="$(cat "$out/image-local.txt")"
  echo "image as the host's runtime holds it: $run_image" >>"$out/receipt.txt"
fi
nft_version="$("$runtime" run --rm --network none --entrypoint /usr/sbin/nft "$run_image" --version 2>/dev/null || echo unknown)"
echo "nftables in the image: $nft_version" >>"$out/receipt.txt"
if [[ -f "$out/restart-policies.txt" ]]; then
  { echo "restart policies:"; sed 's/^/  /' "$out/restart-policies.txt"; } >>"$out/receipt.txt"
fi

echo
cat "$out/receipt.txt"
if [[ ! -s "$out/rows.jsonl" ]]; then
  echo "host-gate: no rows were recorded; see $out/test.log" >&2
  exit 1
fi
if [[ "$status" != 0 ]] || grep -q '"pass":false' "$out/rows.jsonl"; then
  echo "host-gate: FAILED, rows in $out/rows.jsonl" >&2
  exit 1
fi
echo "host-gate: every row as wanted ($(wc -l <"$out/rows.jsonl") rows, $(grep -c '"pass":null' "$out/rows.jsonl" || true) of them not applicable here), receipts in $out"
