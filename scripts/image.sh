#!/usr/bin/env bash
# Claktory's container image for one release and architecture (interface 10):
# the release's Linux build, unpacked, on a pinned Debian with what agents'
# commands need, run as an unprivileged user whose home, the Claktory's home,
# is one volume (/home/claktory). The release's programs are the image's,
# read-only in /opt/claktory, and the home's bin and tools are links to them;
# it starts `factoryd-supervisor supervise` from there. No program in it is
# setuid or setgid. An update is a new image on the same volume.
#
#   scripts/image.sh ARCH TARBALL OUT.tar.xz
#
# ARCH: x86_64 or aarch64. TARBALL: the release's factory-vX-linux-ARCH.tar.gz,
# as scripts/publish.sh makes it. OUT.tar.xz: a docker-archive compressed with
# xz, which a host loads with `podman load` or `docker load`; it's loaded
# again here, and refused unless that gives the image just built. Prints two
# lines, `sha256 <OUT's SHA-256>` and `id sha256:<the image's config
# digest>`: publish.sh puts both in the signed latest.json, and a host runs
# only an image whose loaded id is the one named there.
#
# The image has no update channel of its own (FACTORY_UPDATE_URL=none): a
# Claktory in a container is updated by its host, to a new image on the same
# volume.
#
# Reproducible: the same TARBALL and SOURCE_DATE_EPOCH (the release
# commit's time, by default 0) give the same id. Debian comes as its image
# pinned by digest, and its packages from snapshot.debian.org at a fixed
# date (both below); every file's time is SOURCE_DATE_EPOCH, and nothing that
# records the time of the build (apt's lists, logs and caches) is kept.
# Needs podman (or docker with buildx's --platform); the other architecture
# builds under emulation, which only runs apt-get here.
set -euo pipefail
usage="usage: scripts/image.sh x86_64|aarch64 TARBALL OUT.tar.xz"
arch="${1:?$usage}" tarball="${2:?$usage}" out="${3:?$usage}"
case "$arch" in
  x86_64) platform=linux/amd64 base=sha256:311f7a192fd9a92b165a86b32fa3aae9005b11849bfb1db2d4fd784559ee464f ;;
  aarch64) platform=linux/arm64 base=sha256:2c7d65beae867ab7d97e2dac88cd42dc17224fe1bc8e763c350bc2ce34962a1f ;;
  *) echo "$usage" >&2; exit 2 ;;
esac
# Debian 12's packages as they were on this day. A newer day is a new pin.
SNAPSHOT=20261129T000000Z
# nftables: a host loads each member's network rules with a one-shot
# container of this image in the member's network namespace, running nft
# with only NET_ADMIN, so no host needs nsenter or root for it.
PACKAGES="bash ca-certificates curl git less nftables openssh-client procps python3 tini unzip xz-utils zstd"
epoch="${SOURCE_DATE_EPOCH:-0}"
[[ -f "$tarball" ]] || { echo "$tarball isn't there" >&2; exit 1; }
engine=podman
command -v podman >/dev/null || engine=docker

work="$(mktemp -d)"
ref="localhost/claktory-image:$arch"
trap 'rm -rf "$work"; "$engine" rmi -f "$ref" >/dev/null 2>&1 || true' EXIT
mkdir -p "$work/release"
tar -xzf "$tarball" -C "$work/release"
[[ -f "$work/release/factoryd" && -f "$work/release/claktory-apps" && -d "$work/release/tools" ]] ||
  { echo "$tarball isn't a Claktory release for Linux" >&2; exit 1; }
case "$(file -b "$work/release/factoryd")" in
  *x86-64*) [[ "$arch" == x86_64 ]] ;;
  *aarch64*) [[ "$arch" == aarch64 ]] ;;
  *) false ;;
esac || { echo "$tarball's factoryd isn't built for $arch" >&2; exit 1; }

# The image's programs, laid out as an install's bin and tools, owned by
# root and read-only to the Claktory: what runs is always this image's,
# never anything in the volume.
opt="$work/opt"
mkdir -p "$opt/bin" "$opt/tools"
for program in factoryd claktory-apps claktory-speech claktory-video-preview; do
  if [[ -f "$work/release/$program" ]]; then install -m 755 "$work/release/$program" "$opt/bin/$program"; fi
done
ln -s factoryd "$opt/bin/factoryd-supervisor"
cp -R "$work/release/apps" "$opt/bin/apps"
for tool in rg jq; do install -m 755 "$work/release/tools/$tool" "$opt/tools/$tool"; done
cp -R "$work/release/tools/LICENSES" "$opt/tools/LICENSES"
chmod -R u=rwX,go=rX "$opt"

cat >"$work/start" <<'START'
#!/bin/sh
# Starts the Claktory this container holds. Its home's bin and tools are
# this image's, read-only; whatever the volume held there before (a
# Claktory installed some other way, an older image's copies) is replaced,
# and releases it kept are removed, so nothing from the volume ever runs as
# the backend or its supervisor.
set -eu
home="$HOME/.factory"
mkdir -p "$home"
chmod 700 "$home"
rm -rf "$home/releases"
for dir in bin tools; do
  if [ "$(readlink "$home/$dir" || true)" != "/opt/claktory/$dir" ]; then
    rm -rf "$home/$dir"
    ln -s "/opt/claktory/$dir" "$home/$dir"
  fi
done
exec /opt/claktory/bin/factoryd-supervisor supervise
START

cat >"$work/Containerfile" <<EOF
FROM docker.io/library/debian@$base
RUN rm -f /etc/apt/sources.list.d/debian.sources \\
 && printf 'deb [check-valid-until=no] http://snapshot.debian.org/archive/debian/$SNAPSHOT bookworm main\ndeb [check-valid-until=no] http://snapshot.debian.org/archive/debian/$SNAPSHOT bookworm-updates main\ndeb [check-valid-until=no] http://snapshot.debian.org/archive/debian-security/$SNAPSHOT bookworm-security main\n' >/etc/apt/sources.list \\
 && apt-get -o Acquire::Retries=3 update -qq \\
 && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends $PACKAGES >/dev/null \\
 && rm -rf /var/lib/apt/lists/* /var/cache/* /var/log/* /var/lib/dpkg/*-old /etc/*- \\
 && find / -xdev -name '__pycache__' -type d -prune -exec rm -rf {} + \\
 && echo 'claktory:x:1000:1000:Claktory:/home/claktory:/bin/bash' >>/etc/passwd \\
 && echo 'claktory:x:1000:' >>/etc/group \\
 && echo 'claktory:*:0:0:99999:7:::' >>/etc/shadow \\
 && find / -xdev -perm /6000 -type f -exec chmod a-s {} + \\
 && mkdir -m 700 /home/claktory && chown 1000:1000 /home/claktory
COPY opt/ /opt/claktory/
COPY --chmod=0755 start /opt/claktory/start
USER 1000:1000
ENV HOME=/home/claktory PATH=/opt/claktory/tools:/usr/local/bin:/usr/bin:/bin FACTORY_UPDATE_URL=none
WORKDIR /home/claktory
VOLUME /home/claktory
ENTRYPOINT ["/usr/bin/tini", "--", "/opt/claktory/start"]
EOF

env -u SOURCE_DATE_EPOCH "$engine" build -q --platform "$platform" --timestamp "$epoch" --no-cache -t "$ref" "$work" >/dev/null
id="$("$engine" image inspect --format '{{.Id}}' "$ref")"
[[ "$id" == sha256:* ]] || id="sha256:$id"
rm -f "$out"
"$engine" save --format docker-archive -o "$work/image.tar" "$ref" >/dev/null
xz -6 -T2 -c "$work/image.tar" >"$out"
"$engine" rmi -f "$ref" >/dev/null
loaded="$("$engine" load -q -i "$out" 2>/dev/null | sed -n 's/^Loaded image[^:]*: *//p' | tail -n 1)"
[[ -n "$loaded" && "$("$engine" image inspect --format '{{.Id}}' "$loaded" 2>/dev/null | sed 's/^sha256://')" == "${id#sha256:}" ]] ||
  { rm -f "$out"; echo "$out doesn't load as the image just built" >&2; exit 1; }
echo "sha256 $(shasum -a 256 "$out" | cut -d' ' -f1)"
echo "id $id"
