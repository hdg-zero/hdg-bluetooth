import QtQuick
import QtQuick.Controls.Basic
import "../theme"

// Bouton réduit à son pictogramme. `text` nomme l'action pour l'infobulle et les lecteurs d'écran.
AbstractButton {
    id: root

    property string glyph: ""
    property color tint: Theme.textSecondary

    focusPolicy: Qt.StrongFocus
    hoverEnabled: true
    implicitWidth: 30
    implicitHeight: 30
    opacity: enabled ? 1 : 0.4
    Accessible.name: text

    HoverHandler { cursorShape: Qt.PointingHandCursor }

    ToolTip {
        visible: root.hovered && root.text !== ""
        delay: 600
        text: root.text
        font.family: Theme.fontFamily
        font.pixelSize: Theme.fontSizeTiny
        palette.toolTipText: Theme.textPrimary
        background: Rectangle {
            radius: Theme.radiusSmall
            color: Theme.card
            border.width: 1
            border.color: Theme.borderModal
        }
    }

    background: Rectangle {
        radius: Theme.radiusControl
        color: root.pressed ? Theme.borderStrong : root.hovered ? Theme.hover : Theme.elevated
        border.width: root.visualFocus ? 2 : 1
        border.color: root.visualFocus ? Theme.accent : root.hovered ? Theme.borderModal : Theme.borderStrong

        Behavior on color { ColorAnimation { duration: Theme.animDurationFast; easing.type: Theme.easingType } }
    }

    contentItem: Item {
        Glyph {
            anchors.centerIn: parent
            text: root.glyph
            color: root.hovered ? Theme.textPrimary : root.tint
        }
    }
}
