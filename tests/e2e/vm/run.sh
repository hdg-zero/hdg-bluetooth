#!/usr/bin/env bash
# Démarre un vrai noyau Arch Linux dans QEMU et y exécute une commande.
#
#   ROOTFS=/chemin/arch tests/e2e/vm/run.sh COMMANDE...
#
# La racine Arch est montée en lecture seule (9p) sous un overlay en mémoire : rien de ce que font les tests
# ne survit à l'arrêt de la machine. Seul le dossier OUT est inscriptible. KVM est utilisé s'il est présent.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
rootfs="${ROOTFS:?ROOTFS doit désigner une racine Arch Linux préparée par prepare-rootfs.sh}"
out="${OUT:-$repo/target/e2e}"
memory="${VM_MEMORY:-3G}"
cpus="${VM_CPUS:-$(nproc)}"
limit="${VM_TIMEOUT:-900}"

mkdir -p "$out"
rm -f "$out/status"
printf '%s\n' "$*" >"$out/command"
echo "$((limit - 60))" >"$out/limit"

kernel="$(basename "$(find "$rootfs/usr/lib/modules" -mindepth 1 -maxdepth 1 -type d | sort -V | tail -1)")"
modules="$rootfs/usr/lib/modules/$kernel"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Initramfs minimal : busybox et les seuls modules nécessaires au montage de la racine.
mkdir -p "$work/initrd/bin" "$work/initrd/mod"
cp "$rootfs/usr/bin/busybox" "$work/initrd/bin/busybox"
install -m 755 "$here/initramfs-init" "$work/initrd/init"
: >"$work/initrd/mod/order"
for module in 9p 9pnet_virtio overlay; do
    while read -r action path _; do
        [ "$action" = insmod ] || continue
        name="$(basename "$path" .ko.zst)"
        [ -e "$work/initrd/mod/$name.ko" ] && continue
        zstd -dqf "$rootfs/usr/lib/modules/${path#*/lib/modules/}" -o "$work/initrd/mod/$name.ko"
        echo "$name" >>"$work/initrd/mod/order"
    done < <(modprobe -d "$rootfs/usr" -S "$kernel" --show-depends "$module" 2>/dev/null ||
        modprobe -d "$rootfs" -S "$kernel" --show-depends "$module")
done
(cd "$work/initrd" && find . -print0 | cpio --null -o -H newc --quiet) | zstd -q -1 >"$work/initrd.img"

accel=(-accel "tcg,thread=multi" -cpu max)
if [ -w /dev/kvm ]; then
    accel=(-accel kvm -cpu host)
fi
echo "Accélération : ${accel[1]}"

timeout --foreground "$limit" qemu-system-x86_64 "${accel[@]}" \
    -m "$memory" -smp "$cpus" -nographic -no-reboot -nodefaults -serial stdio \
    -kernel "$modules/vmlinuz" -initrd "$work/initrd.img" \
    -append "console=ttyS0 quiet loglevel=3 panic=-1 mitigations=off systemd.show_status=false systemd.unit=hdg-e2e.target" \
    -virtfs "local,path=$rootfs,mount_tag=root,security_model=none,readonly=on,multidevs=remap" \
    -virtfs "local,path=$repo,mount_tag=repo,security_model=none,readonly=on,multidevs=remap" \
    -virtfs "local,path=$out,mount_tag=out,security_model=none,multidevs=remap" \
    -device virtio-rng-pci </dev/null || true

status="$(cat "$out/status" 2>/dev/null || echo 125)"
[ "$status" = 125 ] && echo "La machine virtuelle s'est arrêtée sans rendre de résultat." >&2
exit "$status"
