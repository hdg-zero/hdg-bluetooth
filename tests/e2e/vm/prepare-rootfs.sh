#!/usr/bin/env bash
# Prépare la racine Arch Linux de la machine virtuelle : une archive, puis un dossier à passer dans ROOTFS.
#
#   prepare-rootfs.sh build ARCHIVE.tar.zst    construit l'archive (docker ou podman)
#   prepare-rootfs.sh unpack ARCHIVE.tar.zst DOSSIER   la déploie (root, pour garder les propriétaires)
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

case "${1:-}" in
build)
    archive="${2:?archive à créer}"
    engine="${ENGINE:-$(command -v docker || command -v podman)}"
    # DOCKER_ARGS : arguments supplémentaires, par exemple « --build-arg BASE=mon-miroir ».
    # shellcheck disable=SC2086
    "$engine" build ${DOCKER_ARGS:-} -t hdg-bluetooth-e2e -f "$here/Dockerfile" "$here/.."
    container="$("$engine" create hdg-bluetooth-e2e true)"
    trap '"$engine" rm -f "$container" >/dev/null' EXIT
    "$engine" export "$container" | zstd -q -T0 -3 -o "$archive" -f
    ;;
unpack)
    archive="${2:?archive}" folder="${3:?dossier}"
    mkdir -p "$folder"
    tar --zstd -xpf "$archive" -C "$folder" --numeric-owner
    # Docker exporte ces fichiers vides : systemd les remplit au démarrage.
    : >"$folder/etc/machine-id"
    ;;
*)
    sed -n '2,6s/^# \{0,1\}//p' "${BASH_SOURCE[0]}"
    exit 2
    ;;
esac
