import QtQuick
import QtQuick.Controls.Basic
import "../theme"

// Bouton rond réduit à son pictogramme. `text` nomme l'action pour l'infobulle et les lecteurs d'écran.
AbstractButton {
    id: root

    property string glyph: ""
    property color tint: Theme.textSecondary

    focusPolicy: Qt.StrongFocus
    hoverEnabled: true
    implicitWidth: 32
    implicitHeight: 32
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
            color: Theme.plate
            border.width: 1
            border.color: Theme.rim
        }
    }

    background: Rectangle {
        radius: height / 2
        color: root.pressed ? Theme.active : root.hovered ? Theme.hover : "transparent"
        border.width: root.visualFocus ? 2 : 0
        border.color: Theme.accent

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
