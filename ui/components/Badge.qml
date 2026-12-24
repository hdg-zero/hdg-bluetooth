import QtQuick
import "../theme"

// Étiquette d'état ou de catégorie.
Rectangle {
    id: root

    property string text: ""
    property color tint: Theme.accent

    implicitWidth: label.implicitWidth + 2 * Theme.spacingSm
    implicitHeight: label.implicitHeight + Theme.spacingXs
    radius: Theme.radiusCard
    color: Theme.withAlpha(tint, 0.16)
    border.width: 1
    border.color: Theme.withAlpha(tint, 0.45)

    UiText {
        id: label
        anchors.centerIn: parent
        text: root.text
        color: root.tint
        font.pixelSize: Theme.fontSizeTiny
        font.weight: Font.Medium
    }
}
