import QtQuick
import "../theme"

// Jauge : batterie d'un appareil, avancement d'un transfert.
Rectangle {
    id: root

    property real ratio: 0
    property color tint: Theme.accent

    implicitWidth: 44
    implicitHeight: 5
    radius: height / 2
    color: Theme.borderStrong

    Rectangle {
        width: root.ratio > 0 ? Math.max(root.height, root.width * Math.min(1, root.ratio)) : 0
        height: root.height
        radius: root.radius
        color: root.tint

        Behavior on width { NumberAnimation { duration: 200; easing.type: Theme.easingType } }
    }
}
