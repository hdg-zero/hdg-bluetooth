import QtQuick
import QtQuick.Layouts
import QtQuick.Controls.Basic
import "../components"
import "../services"
import "../theme"

// Ligne d'un appareil. Un clic ouvre le détail ; le bouton connecte, déconnecte ou appaire.
AbstractButton {
    id: root

    required property string path
    property bool selected: false
    // Dernier état connu : la ligne reste lisible pendant qu'elle disparaît.
    property var device: Agent.device(path)
    readonly property string busyText: ({
        connecting: qsTr("Connexion…"),
        disconnecting: qsTr("Déconnexion…"),
        pairing: qsTr("Appairage…"),
        forgetting: qsTr("Oubli…")
    })[device.busy] ?? ""

    // Qualité du son en cours : ce qu'on veut savoir d'un casque connecté.
    readonly property string sound: {
        const audio = device.audio;
        return audio?.profiles.find(p => p.name === audio.active)?.label ?? "";
    }

    signal opened()

    Connections {
        target: Agent
        function onDevicesChanged() {
            root.device = Agent.device(root.path) ?? root.device;
        }
    }

    focusPolicy: Qt.NoFocus
    hoverEnabled: true
    leftPadding: Theme.spacingLg
    rightPadding: Theme.spacingMd
    onClicked: opened()
    Accessible.name: device.name
    Accessible.description: status.text + (device.connected ? qsTr(", connecté") : "")

    HoverHandler { cursorShape: Qt.PointingHandCursor }

    background: Card {
        color: root.pressed || root.hovered ? Theme.hover : Theme.card
        border.color: root.selected ? Theme.accent : root.hovered ? Theme.borderStrong : Theme.borderSubtle

        ActiveMark {
            anchors.fill: parent
            shown: root.device.connected
        }

        Behavior on color { ColorAnimation { duration: Theme.animDurationFast; easing.type: Theme.easingType } }
    }

    contentItem: RowLayout {
        spacing: Theme.spacingMd

        Glyph {
            size: 22
            text: Glyphs.kinds[root.device.kind]
            color: root.device.connected ? Theme.accent : root.device.blocked ? Theme.textMuted : Theme.textSecondary
        }

        ColumnLayout {
            Layout.fillWidth: true
            spacing: 1

            UiText {
                Layout.fillWidth: true
                text: root.device.name
                font.pixelSize: Theme.fontSizeRegular
                font.weight: Font.Medium
                color: root.device.blocked ? Theme.textMuted : Theme.textPrimary
            }
            UiText {
                id: status
                Layout.fillWidth: true
                secondary: true
                font.pixelSize: Theme.fontSizeTiny
                text: root.busyText !== "" ? root.busyText
                    : root.device.blocked ? qsTr("Bloqué")
                    : root.sound !== "" ? root.sound
                    : root.device.label
            }
        }

        // Batterie, ou force du signal d'un appareil à portée.
        RowLayout {
            visible: root.device.battery !== null && root.device.connected
            spacing: Theme.spacingXs

            UsageBar {
                ratio: (root.device.battery ?? 0) / 100
                tint: (root.device.battery ?? 100) <= 15 ? Theme.danger : Theme.accent
            }
            UiText {
                Layout.minimumWidth: 34
                horizontalAlignment: Text.AlignRight
                color: (root.device.battery ?? 100) <= 15 ? Theme.danger : Theme.textSecondary
                font.pixelSize: Theme.fontSizeTiny
                font.features: ({ tnum: 1 })
                text: qsTr("%1 %").arg(root.device.battery ?? 0)
            }
        }
        Glyph {
            visible: !root.device.paired && root.device.rssi !== null
            size: 14
            text: Glyphs.signal(root.device.rssi ?? -100)
        }

        Spinner {
            visible: root.busyText !== ""
            Layout.rightMargin: 7
        }
        ActionButton {
            visible: root.busyText === "" && !root.device.blocked
                && (root.hovered || root.selected || !root.device.connected)
            focusPolicy: Qt.NoFocus
            text: root.device.connected ? qsTr("Déconnecter") : root.device.paired ? qsTr("Connecter") : qsTr("Appairer")
            onClicked: {
                const action = root.device.connected ? "disconnect" : root.device.paired ? "connect" : "pair";
                Agent.request(action, { device: root.path });
            }
        }
    }
}
