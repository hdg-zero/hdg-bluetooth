pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts
import Quickshell
import "../components"
import "../services"
import "../theme"

// Page principale : l'adaptateur en tête, puis les appareils connectés, appairés et à proximité.
ColumnLayout {
    id: root

    property bool scanning: false
    property bool switching: false
    readonly property var transfer: Agent.transfers.length > 0 ? Agent.transfers[0] : null

    signal opened(string path)

    spacing: 0

    function toggleScan() {
        if (Agent.powered) {
            setScan(!root.scanning);
        }
    }

    // Chercher fatigue la liaison audio : la recherche s'arrête d'elle-même.
    function setScan(on) {
        root.scanning = on;
        Agent.request("scan", { on: on }, error => {
            if (error) {
                root.scanning = false;
                Agent.failed(error);
            }
        });
        if (on) {
            limit.restart();
        } else {
            limit.stop();
        }
    }

    function rows() {
        const groups = [
            [qsTr("Connectés"), Agent.devices.filter(d => d.connected)],
            [qsTr("Appairés"), Agent.devices.filter(d => !d.connected && (d.paired || d.blocked))],
            [qsTr("À proximité"), Agent.devices.filter(d => !d.connected && !d.paired && !d.blocked && !d.anonymous)]
        ];
        return groups.filter(([, devices]) => devices.length > 0)
            .reduce((rows, [title, devices]) => [...rows, "#" + title, ...devices.map(d => d.path)], []);
    }

    Timer {
        id: limit
        interval: 30000
        onTriggered: root.setScan(false)
    }

    Connections {
        target: Agent
        // Premier lancement, sans aucun appareil : chercher est la seule chose utile à faire.
        function onReadyChanged() {
            if (Agent.powered && !Agent.devices.some(d => d.paired)) {
                root.setScan(true);
            }
        }
        function onPoweredChanged() {
            if (!Agent.powered) {
                root.scanning = false;
                limit.stop();
            }
        }
    }

    // --- En-tête -------------------------------------------------------------------------
    RowLayout {
        Layout.fillWidth: true
        Layout.margins: Theme.spacingXl
        Layout.bottomMargin: Theme.spacingLg
        spacing: Theme.spacingMd

        Logo { lit: Agent.powered }

        ColumnLayout {
            Layout.fillWidth: true
            spacing: 0

            UiText {
                text: qsTr("Bluetooth")
                font.pixelSize: Theme.fontSizeTitle
                font.weight: Font.Medium
                Accessible.role: Accessible.Heading
            }
            UiText {
                Layout.fillWidth: true
                secondary: true
                font.pixelSize: Theme.fontSizeTiny
                text: !Agent.adapter ? qsTr("Indisponible")
                    : !Agent.powered ? qsTr("Éteint")
                    : Agent.adapter.discoverable ? qsTr("Visible sous le nom « %1 »").arg(Agent.adapter.name)
                    : Agent.connectedCount === 0 ? qsTr("Aucun appareil connecté")
                    : Agent.connectedCount === 1 ? qsTr("1 appareil connecté")
                    : qsTr("%1 appareils connectés").arg(Agent.connectedCount)
            }
        }

        Toggle {
            visible: Agent.adapter !== null
            checked: Agent.powered
            busy: root.switching
            Accessible.name: qsTr("Bluetooth")
            onToggled: {
                root.switching = true;
                Agent.request("power", { on: !Agent.powered }, error => {
                    root.switching = false;
                    if (error) {
                        Agent.failed(error);
                    }
                });
            }
        }
    }

    RowLayout {
        Layout.fillWidth: true
        Layout.leftMargin: Theme.spacingXl
        Layout.rightMargin: Theme.spacingXl
        Layout.bottomMargin: Theme.spacingSm
        visible: Agent.powered
        spacing: Theme.spacingSm

        ActionButton {
            glyph: Glyphs.search
            busy: root.scanning
            checked: root.scanning
            text: root.scanning ? qsTr("Recherche…") : qsTr("Rechercher")
            onClicked: root.toggleScan()
        }
        ActionButton {
            glyph: Glyphs.visible
            checked: Agent.powered && Agent.adapter.discoverable
            text: checked ? qsTr("Visible") : qsTr("Rendre visible")
            onClicked: Agent.request("discoverable", { on: !checked })
        }
    }

    // --- Appareils -----------------------------------------------------------------------
    ListView {
        id: view
        Layout.fillWidth: true
        Layout.fillHeight: true
        Layout.leftMargin: Theme.spacingXl
        Layout.rightMargin: Theme.spacingXl
        visible: Agent.powered && count > 0
        clip: true
        spacing: 6
        bottomMargin: Theme.spacingMd
        boundsBehavior: Flickable.StopAtBounds
        activeFocusOnTab: true
        keyNavigationEnabled: false
        currentIndex: -1
        onActiveFocusChanged: if (activeFocus && (currentIndex < 0 || currentItem?.title)) step(1)

        // Appareil suivant ou précédent : les titres ne se sélectionnent pas.
        function step(by: int): void {
            let index = currentIndex + by;
            while (model.values[index]?.startsWith("#")) {
                index += by;
            }
            if (index >= 0 && index < count) {
                currentIndex = index;
            }
        }

        model: ScriptModel { values: root.rows() }

        delegate: Item {
            id: cell

            required property string modelData
            required property int index
            readonly property bool title: modelData.startsWith("#")

            width: ListView.view.width
            height: title ? 32 : 58

            UiText {
                visible: cell.title
                anchors.left: parent.left
                anchors.bottom: parent.bottom
                anchors.bottomMargin: 2
                text: cell.modelData.slice(1)
                color: Theme.textMuted
                font.pixelSize: Theme.fontSizeTiny
                font.capitalization: Font.AllUppercase
                Accessible.role: Accessible.Heading
            }

            Loader {
                anchors.fill: parent
                active: !cell.title
                sourceComponent: DeviceRow {
                    path: cell.modelData
                    selected: view.activeFocus && view.currentIndex === cell.index
                    onOpened: root.opened(cell.modelData)
                }
            }
        }

        Keys.onUpPressed: step(-1)
        Keys.onDownPressed: step(1)
        Keys.onReturnPressed: if (currentItem && !currentItem.title) root.opened(currentItem.modelData)
        Keys.onSpacePressed: {
            const device = currentItem && !currentItem.title ? Agent.device(currentItem.modelData) : null;
            if (device && !device.busy) {
                Agent.request(device.connected ? "disconnect" : device.paired ? "connect" : "pair", { device: device.path });
            }
        }

        add: Transition { NumberAnimation { property: "opacity"; from: 0; to: 1; duration: Theme.animDurationSlow } }
        remove: Transition { NumberAnimation { property: "opacity"; to: 0; duration: Theme.animDurationFast } }
        displaced: Transition {
            NumberAnimation { properties: "y"; duration: Theme.animDurationSlow; easing.type: Theme.easingType }
            // Une apparition interrompue par un déplacement resterait transparente.
            NumberAnimation { property: "opacity"; to: 1; duration: Theme.animDurationFast }
        }
        move: Transition {
            NumberAnimation { properties: "y"; duration: Theme.animDurationSlow; easing.type: Theme.easingType }
        }
    }

    Item {
        Layout.fillWidth: true
        Layout.fillHeight: true
        visible: !view.visible

        Card {
            anchors.fill: notice
            anchors.margins: -Theme.spacingXl
        }
        Notice {
            id: notice

            readonly property string kind: !Agent.ready ? "waiting"
                : !Agent.state.running ? "stopped"
                : !Agent.adapter ? "missing"
                : !Agent.powered ? "off"
                : root.scanning ? "searching" : "empty"

            anchors.centerIn: parent
            anchors.verticalCenterOffset: -Theme.spacingXl
            width: parent.width - 4 * Theme.spacingXl
            glyph: ({ stopped: Glyphs.offline, missing: Glyphs.bluetoothOff, off: Glyphs.bluetoothOff,
                      searching: Glyphs.search })[kind] ?? Glyphs.bluetooth
            title: ({
                waiting: qsTr("Connexion à l'agent…"),
                stopped: qsTr("Service arrêté"),
                missing: qsTr("Aucun adaptateur"),
                off: qsTr("Bluetooth éteint"),
                searching: qsTr("Recherche en cours"),
                empty: qsTr("Aucun appareil")
            })[kind]
            detail: ({
                waiting: "",
                stopped: qsTr("Le service qui gère le Bluetooth ne tourne pas."),
                missing: qsTr("Aucun contrôleur Bluetooth n'est reconnu. Pour en savoir plus :"),
                off: qsTr("Les appareils connus se reconnecteront dès que vous l'allumerez."),
                searching: qsTr("Mettez l'appareil en mode appairage. Il apparaîtra ici."),
                empty: qsTr("Lancez une recherche pour appairer un casque, un clavier, un téléphone…")
            })[kind]
            command: ({ stopped: "sudo systemctl start hdg-bluetooth", missing: "hdg-bluetooth doctor" })[kind] ?? ""
            action: ({ off: qsTr("Allumer"), empty: qsTr("Rechercher") })[kind] ?? ""
            busy: root.switching
            onTriggered: {
                if (kind === "off") {
                    root.switching = true;
                    Agent.request("power", { on: true }, error => {
                        root.switching = false;
                        if (error) {
                            Agent.failed(error);
                        }
                    });
                } else {
                    root.setScan(true);
                }
            }
        }
    }

    // --- Transfert le plus récent ----------------------------------------------------------
    TransferCard {
        Layout.fillWidth: true
        Layout.margins: Theme.spacingXl
        Layout.topMargin: 0
        visible: root.transfer !== null
        transfer: root.transfer
        others: Agent.transfers.length - 1
    }
}
