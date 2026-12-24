import QtQuick
import QtQuick.Controls.Basic
import "../theme"

// Interrupteur. `checked` suit l'état du démon et ne change pas au clic : seul le démon
// dit ce qui est vrai. `busy` indique que la demande est partie.
AbstractButton {
    id: root

    property bool busy: false

    checkable: false
    onClicked: toggled()
    focusPolicy: Qt.StrongFocus
    hoverEnabled: true
    implicitWidth: 40
    implicitHeight: 22
    padding: 0
    opacity: enabled ? 1 : 0.4
    Accessible.role: Accessible.CheckBox
    Accessible.checked: checked

    HoverHandler { cursorShape: Qt.PointingHandCursor }

    background: Rectangle {
        radius: height / 2
        color: root.checked ? (root.hovered ? Theme.accentHover : Theme.accent) : root.hovered ? Theme.hover : Theme.elevated
        border.width: 1
        border.color: root.checked ? Theme.accentHover : root.hovered ? Theme.borderModal : Theme.borderStrong

        Behavior on color { ColorAnimation { duration: Theme.animDurationFast; easing.type: Theme.easingType } }

        Rectangle {
            visible: root.visualFocus
            anchors.fill: parent
            anchors.margins: -3
            radius: height / 2
            color: "transparent"
            border.width: 2
            border.color: Theme.accent
        }
    }

    contentItem: Item {
        Rectangle {
            width: 14
            height: 14
            y: 4
            x: root.checked ? root.width - 4 - width : 4
            radius: height / 2
            color: root.checked ? Theme.accentInk : Theme.textSecondary

            Behavior on x { NumberAnimation { duration: Theme.animDurationFast; easing.type: Theme.easingType } }
            Behavior on color { ColorAnimation { duration: Theme.animDurationFast; easing.type: Theme.easingType } }

            SequentialAnimation on opacity {
                running: root.busy
                loops: Animation.Infinite
                alwaysRunToEnd: true
                NumberAnimation { to: 0.3; duration: 450; easing.type: Easing.InOutSine }
                NumberAnimation { to: 1; duration: 450; easing.type: Easing.InOutSine }
            }
        }
    }
}
