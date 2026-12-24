import QtQuick
import QtQuick.Controls.Basic
import "../theme"

// Interrupteur Verre noir. `checked` suit l'état du démon et ne change pas au clic : seul le démon
// dit ce qui est vrai. `busy` indique que la demande est partie.
AbstractButton {
    id: root

    property bool busy: false

    checkable: false
    onClicked: toggled()
    focusPolicy: Qt.StrongFocus
    hoverEnabled: true
    implicitWidth: 46
    implicitHeight: 26
    padding: 0
    opacity: enabled ? 1 : 0.4
    Accessible.role: Accessible.CheckBox
    Accessible.checked: checked

    HoverHandler { cursorShape: Qt.PointingHandCursor }

    background: Item {
        Rectangle {
            anchors.fill: parent
            radius: height / 2
            color: Theme.fillSubtle
            border.width: 1
            border.color: Theme.rim

            // Piste creusée : le haut est plus sombre.
            Rectangle {
                anchors.fill: parent
                anchors.margins: 1
                radius: height / 2
                gradient: Gradient {
                    GradientStop { position: 0.0; color: Qt.rgba(0, 0, 0, 0.45) }
                    GradientStop { position: 0.5; color: "transparent" }
                }
            }
        }

        Rectangle {
            anchors.fill: parent
            radius: height / 2
            opacity: root.checked ? 1 : 0
            gradient: Gradient {
                orientation: Gradient.Horizontal
                GradientStop { position: 0.0; color: Theme.accent }
                GradientStop { position: 1.0; color: Theme.withAlpha(Theme.accent, 0.45) }
            }

            Behavior on opacity {
                NumberAnimation { duration: Theme.animDurationSlow; easing.type: Theme.easingType }
            }
        }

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
            id: knob
            width: root.pressed ? 26 : 20
            height: 20
            y: 3
            x: root.checked ? root.width - 3 - width : 3
            radius: height / 2
            border.width: 1
            border.color: Qt.rgba(1, 1, 1, 0.9)
            gradient: Gradient {
                GradientStop { position: 0.0; color: Qt.rgba(1, 1, 1, 0.97) }
                GradientStop { position: 0.55; color: Qt.rgba(235 / 255, 242 / 255, 248 / 255, 0.85) }
                GradientStop { position: 1.0; color: Qt.rgba(205 / 255, 216 / 255, 226 / 255, 0.8) }
            }

            Behavior on x { NumberAnimation { duration: 320; easing.type: Easing.OutBack; easing.overshoot: 1.4 } }
            Behavior on width { NumberAnimation { duration: 180; easing.type: Theme.easingType } }

            SequentialAnimation on opacity {
                running: root.busy
                loops: Animation.Infinite
                alwaysRunToEnd: true
                NumberAnimation { to: 0.45; duration: 450; easing.type: Easing.InOutSine }
                NumberAnimation { to: 1; duration: 450; easing.type: Easing.InOutSine }
            }
        }
    }
}
