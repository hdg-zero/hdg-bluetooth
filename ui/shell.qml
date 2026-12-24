//@ pragma AppId hdg-bluetooth
//@ pragma UseQApplication
import QtQuick
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import "components"
import "pages"
import "services"
import "theme"

// Fenêtre du gestionnaire. Le processus s'arrête quand elle se ferme : rien ne tourne en son absence.
ShellRoot {
    id: shell

    FloatingWindow {
        id: window

        // Appareil ouvert, ou chaîne vide pour la liste.
        property string opened: ""
        readonly property var device: opened === "" ? null : Agent.device(opened)

        title: qsTr("Bluetooth")
        implicitWidth: 440
        implicitHeight: 680
        minimumSize: Qt.size(360, 480)
        color: "transparent"
        onClosed: Qt.quit()
        onDeviceChanged: if (device === null) opened = ""

        function leave() {
            if (opened !== "") {
                opened = "";
            } else {
                Qt.quit();
            }
        }

        Rectangle {
            id: surface
            anchors.fill: parent
            color: Theme.glass
            focus: true

            Keys.onEscapePressed: window.leave()
            Keys.onPressed: event => {
                const control = event.modifiers & Qt.ControlModifier;
                if (event.key === Qt.Key_F5 || (control && event.key === Qt.Key_R)) {
                    list.toggleScan();
                } else if (event.key === Qt.Key_Backspace && window.opened !== "") {
                    window.leave();
                } else if (control && (event.key === Qt.Key_W || event.key === Qt.Key_Q)) {
                    Qt.quit();
                } else {
                    return;
                }
                event.accepted = true;
            }

            Item {
                id: pages
                anchors.fill: parent
                enabled: !prompt.visible
                clip: true

                DeviceList {
                    id: list
                    width: parent.width
                    height: parent.height
                    x: window.device ? -width * 0.25 : 0
                    opacity: window.device ? 0 : 1
                    visible: opacity > 0
                    enabled: !window.device
                    onOpened: path => window.opened = path

                    Behavior on x { NumberAnimation { duration: Theme.animDurationSlow; easing.type: Theme.easingType } }
                    Behavior on opacity { NumberAnimation { duration: Theme.animDurationFast } }
                }

                DevicePage {
                    id: page
                    width: parent.width
                    height: parent.height
                    x: window.device ? 0 : width
                    visible: x < width
                    enabled: window.device !== null
                    current: window.device
                    onClosed: window.opened = ""

                    Behavior on x { NumberAnimation { duration: Theme.animDurationSlow; easing.type: Theme.easingType } }
                }
            }

            // Erreur de la dernière action.
            Rectangle {
                id: toast

                property string message: ""
                readonly property bool shown: hide.running || hover.hovered

                anchors.horizontalCenter: parent.horizontalCenter
                y: shown ? parent.height - height - Theme.spacingLg : parent.height
                visible: y < parent.height
                width: Math.min(parent.width - 2 * Theme.spacingLg, content.implicitWidth + 2 * Theme.spacingLg)
                height: content.height + 2 * Theme.spacingMd
                radius: Theme.radiusMedium
                color: Theme.plate
                Accessible.role: Accessible.AlertMessage
                Accessible.name: message

                Behavior on y { NumberAnimation { duration: Theme.animDurationSlow; easing.type: Theme.easingType } }

                HoverHandler { id: hover }
                TapHandler { onTapped: hide.stop() }
                Timer { id: hide; interval: 6000 }

                RowLayout {
                    id: content
                    anchors.centerIn: parent
                    width: parent.width - 2 * Theme.spacingLg
                    spacing: Theme.spacingSm

                    Glyph {
                        text: Glyphs.warning
                        color: Theme.danger
                    }
                    UiText {
                        Layout.fillWidth: true
                        text: toast.message
                        wrapMode: Text.Wrap
                        maximumLineCount: 4
                    }
                }
                GlassRim {
                    anchors.fill: parent
                    radius: parent.radius
                }
            }

            PromptCard {
                id: prompt
                anchors.fill: parent
                question: Agent.prompt
            }
        }

        // Fichiers glissés sur la fenêtre d'un appareil.
        DropArea {
            id: drop
            anchors.fill: parent
            enabled: window.device !== null && window.device.receivesFiles
            keys: ["text/uri-list"]
            onDropped: event => page.send(event.urls)

            Rectangle {
                anchors.fill: parent
                visible: drop.containsDrag
                color: Theme.scrim

                UiText {
                    anchors.centerIn: parent
                    text: qsTr("Déposer pour envoyer")
                    font.pixelSize: Theme.fontSizeLarge
                    font.weight: Font.DemiBold
                }
            }
        }
    }

    Connections {
        target: Agent
        function onFailed(message) {
            toast.message = message.charAt(0).toUpperCase() + message.slice(1);
            hide.restart();
        }
    }

    // Commandes de `hdg-bluetooth ui`.
    IpcHandler {
        target: "window"

        // Refermer puis rouvrir ramène la fenêtre sur le bureau courant, au premier plan.
        function show(): void {
            window.visible = false;
            window.visible = true;
        }

        function toggle(): void {
            Qt.quit();
        }
    }
}
