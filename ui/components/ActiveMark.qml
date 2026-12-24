import QtQuick
import "../theme"

// Marque de l'élément actif : teinte d'accent et trait à gauche.
Rectangle {
    id: root

    property bool shown: true

    radius: Theme.radiusCard
    color: Theme.withAlpha(Theme.accent, 0.13)
    opacity: shown ? 1 : 0
    visible: opacity > 0

    Behavior on opacity { NumberAnimation { duration: Theme.animDurationFast; easing.type: Theme.easingType } }

    Rectangle {
        anchors.verticalCenter: parent.verticalCenter
        width: 3
        height: parent.height - 2 * Theme.spacingMd
        radius: 2
        color: Theme.accent
    }
}
