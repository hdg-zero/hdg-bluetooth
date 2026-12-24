import QtQuick
import QtQuick.Controls.Basic
import "../theme"

// Bouton en pilule. `primary` : l'action attendue ; `danger` : ce qui ne se défait pas.
AbstractButton {
    id: root

    property string glyph: ""
    property bool primary: false
    property bool danger: false
    property bool busy: false
    readonly property color ink: primary ? Theme.accentInk
        : danger ? Theme.danger
        : checked || hovered ? Theme.textPrimary : Theme.textSecondary

    focusPolicy: Qt.StrongFocus
    hoverEnabled: true
    leftPadding: text === "" ? 9 : 14
    rightPadding: leftPadding
    topPadding: 7
    bottomPadding: 7
    opacity: enabled ? 1 : 0.4
    Accessible.name: text

    HoverHandler { cursorShape: Qt.PointingHandCursor }

    background: Rectangle {
        radius: height / 2
        color: root.primary
            ? (root.pressed ? Qt.darker(Theme.accent, 1.15) : root.hovered ? Qt.lighter(Theme.accent, 1.1) : Theme.accent)
            : root.pressed ? Theme.active : root.hovered ? Theme.hover : Theme.fillSubtle
        border.width: root.visualFocus ? 2 : root.primary ? 0 : 1
        border.color: root.visualFocus ? Theme.accent
            : root.danger ? Theme.withAlpha(Theme.danger, 0.35) : Theme.fillSubtleEdge

        SelectionLens {
            anchors.fill: parent
            shown: root.checked && !root.primary
        }

        Behavior on color { ColorAnimation { duration: Theme.animDurationFast; easing.type: Theme.easingType } }
    }

    contentItem: Row {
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
            size: 14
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
