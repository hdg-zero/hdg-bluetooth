#!/usr/bin/env bash
# Lance les essais de bout en bout, un fichier par machine virtuelle, plusieurs à la fois.
#
#   ROOTFS=/chemin/arch tests/e2e/run.sh [ARGUMENTS DE PYTEST]
#
# Avec des arguments, une seule machine les exécute : « run.sh test_audio.py -k volume ».
# Les journaux de chaque machine vont dans target/e2e/<fichier>/.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../.."
: "${ROOTFS:?racine Arch, voir tests/e2e/vm/prepare-rootfs.sh}"
export ROOTFS VM_CPUS="${VM_CPUS:-2}" VM_MEMORY="${VM_MEMORY:-2G}"

rm -rf target/stage
make -s install DESTDIR=target/stage PROFILE="${PROFILE:-debug}"

run_one() {
    local name="$1" out started status=0
    shift
    out="target/e2e/$name"
    rm -rf "$out"
    mkdir -p "$out"
    started=$SECONDS
    OUT="$PWD/$out" tests/e2e/vm/run.sh \
        "modprobe -a hci_vhci rfcomm hidp uhid uinput; cd /work/tests/e2e && /opt/bench/bin/pytest -q -p no:cacheprovider -o faulthandler_timeout=120 $(printf '%q ' "$@")" \
        >"$out/console.log" 2>&1 || status=$?
    if [ "$status" = 0 ]; then
        echo "✓ $name ($((SECONDS - started)) s)"
    else
        echo "✗ $name (état $status), voir $out"
        # La console porte un horodatage de noyau devant chaque ligne.
        sed 's/^\[[^]]*\] [^:]*: //' "$out/console.log" | tail -n 80
        return 1
    fi
}

run_file() {
    run_one "${1%.py}" "$1"
}
export -f run_one run_file

if [ $# -gt 0 ]; then
    run_one selection "$@"
    exit
fi
jobs="${JOBS:-$(($(nproc) / VM_CPUS > 0 ? $(nproc) / VM_CPUS : 1))}"
find tests/e2e -name 'test_*.py' -printf '%f\n' | sort | xargs -P "$jobs" -I{} bash -c 'run_file {}'
