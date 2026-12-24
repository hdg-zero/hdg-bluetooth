#!/usr/bin/env bash
# Contrôle statique de l'interface (réglages : .qmllint.ini). À lancer sur Arch, avec quickshell et qt6-declarative.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

QMLLINT="${QMLLINT:-/usr/lib/qt6/bin/qmllint}"
QML_DIR="${QML_DIR:-/usr/lib/qt6/qml}"

# Chemins absolus : avec un chemin relatif, qmllint ne relie pas les singletons à leur qmldir.
find "$PWD/ui" -name '*.qml' -print0 | xargs -0 "$QMLLINT" --bare -I "$QML_DIR"
