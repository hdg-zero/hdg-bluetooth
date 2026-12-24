import QtQuick
import QtQuick.Controls.Basic
import "../theme"

// Bouton. `primary` : l'action attendue ; `danger` : ce qui ne se défait pas ; `checked` : en cours.
AbstractButton {
    id: root

    property string glyph: ""
    property bool primary: false
    property bool danger: false
    property bool busy: false
    readonly property color ink: primary ? Theme.accentInk : danger ? Theme.danger : Theme.textPrimary
    readonly property color fill: {
        if (primary) {
            return hovered && !pressed ? Theme.accentHover : Theme.accent;
        }
        if (danger) {
            return Theme.withAlpha(Theme.danger, hovered ? 0.28 : 0.18);
        }
        if (checked) {
            return Theme.withAlpha(Theme.accent, hovered ? 0.28 : 0.22);
        }
        return pressed ? Theme.borderStrong : hovered ? Theme.hover : Theme.elevated;
    }
    readonly property color edge: {
        if (visualFocus) {
            return primary ? Theme.textPrimary : Theme.accent;
        }
        if (primary) {
            return Theme.accentHover;
        }
        if (danger) {
            return Theme.withAlpha(Theme.danger, 0.6);
        }
        return checked ? Theme.accent : hovered ? Theme.borderModal : Theme.borderStrong;
    }

    focusPolicy: Qt.StrongFocus
    hoverEnabled: true
    leftPadding: Theme.spacingMd
    rightPadding: Theme.spacingMd
    implicitHeight: 30
    opacity: enabled ? 1 : 0.4
    Accessible.name: text

    HoverHandler { cursorShape: Qt.PointingHandCursor }

    background: Rectangle {
        radius: Theme.radiusControl
        color: root.fill
        border.width: root.visualFocus ? 2 : 1
        border.color: root.edge

        Behavior on color { ColorAnimation { duration: Theme.animDurationFast; easing.type: Theme.easingType } }
    }

    contentItem: Item {
        implicitWidth: row.implicitWidth
        implicitHeight: row.implicitHeight

        Row {
            id: row
            anchors.centerIn: parent
            spacing: 6

            Spinner {
                visible: root.busy
                anchors.verticalCenter: parent.verticalCenter
                size: 14
                color: root.ink
            }
            Glyph {
                visible: root.glyph !== "" && !root.busy
                anchors.verticalCenter: parent.verticalCenter
                width: 16
                height: 16
                size: 15
                text: root.glyph
                color: root.ink
            }
            UiText {
                visible: root.text !== ""
                anchors.verticalCenter: parent.verticalCenter
                text: root.text
                color: root.ink
                font.weight: Font.Medium
            }
        }
    }
}
