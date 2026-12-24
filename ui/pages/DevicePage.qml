pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Dialogs
import QtQuick.Layouts
import "../components"
import "../services"
import "../theme"

// Détail d'un appareil : connexion, son, fichiers et réglages.
Item {
    id: root

    property var current: null
    // Dernier état connu : la page reste remplie pendant qu'elle se retire.
    property var device: null
    property bool confirming: false
    readonly property bool busy: device !== null && device.busy !== null

    signal closed()

    onCurrentChanged: {
        if (current === null) {
            return;
        }
        if (device === null || device.path !== current.path) {
            confirming = false;
            view.contentY = 0;
        }
        device = current;
    }

    function send(urls) {
        const files = urls.map(url => decodeURIComponent(url.toString().replace(/^file:\/\//, "")));
        Agent.request("send", { device: device.path, files: files });
        closed();
    }

    IconButton {
        id: back
        x: Theme.spacingLg
        y: Theme.spacingLg
        z: 1
        glyph: Glyphs.back
        text: qsTr("Retour")
        onClicked: root.closed()
    }

    Flickable {
        id: view
        anchors.fill: parent
        anchors.topMargin: Theme.spacingLg
        contentHeight: column.implicitHeight + 2 * Theme.spacingXl
        boundsBehavior: Flickable.StopAtBounds
        clip: true
        visible: root.device !== null

        ColumnLayout {
            id: column
            x: Theme.spacingXl
            width: view.width - 2 * Theme.spacingXl
            spacing: Theme.spacingLg

            // --- Identité --------------------------------------------------------------
            Rectangle {
                Layout.alignment: Qt.AlignHCenter
                Layout.topMargin: Theme.spacingSm
                implicitWidth: 96
                implicitHeight: 96
                radius: 48
                color: Theme.fillSubtle

                SelectionLens {
                    anchors.fill: parent
                    shown: root.device?.connected ?? false
                }
                Glyph {
                    anchors.centerIn: parent
                    size: 42
                    text: Glyphs.kinds[root.device?.kind ?? "other"]
                    color: root.device?.connected ? Theme.accent : Theme.textSecondary
                }
                GlassRim {
                    anchors.fill: parent
                    radius: 48
                }
            }

            ColumnLayout {
                Layout.fillWidth: true
                spacing: 2

                // Le nom se modifie sur place.
                TextField {
                    id: name
                    Layout.fillWidth: true
                    enabled: root.device?.paired ?? false
                    text: root.device?.name ?? ""
                    maximumLength: 80
                    horizontalAlignment: TextInput.AlignHCenter
                    color: Theme.textPrimary
                    selectionColor: Theme.accent
                    selectedTextColor: Theme.accentInk
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontSizeHeader
                    font.weight: Font.DemiBold
                    Accessible.name: qsTr("Nom de l'appareil")
                    onAccepted: focus = false
                    onEditingFinished: {
                        if (root.device && text !== root.device.name) {
                            Agent.request("rename", { device: root.device.path, name: text });
                        }
                    }
                    Keys.onEscapePressed: {
                        text = root.device.name;
                        focus = false;
                    }
                    background: Rectangle {
                        radius: Theme.radiusSmall
                        color: name.activeFocus ? Theme.active : name.hovered && name.enabled ? Theme.hover : "transparent"
                    }

                    // La saisie rompt la liaison : reprendre le nom confirmé par le démon.
                    Connections {
                        target: root
                        function onDeviceChanged() {
                            if (!name.activeFocus && root.device) {
                                name.text = root.device.name;
                            }
                        }
                    }
                }
                UiText {
                    Layout.fillWidth: true
                    horizontalAlignment: Text.AlignHCenter
                    secondary: true
                    text: {
                        const device = root.device;
                        if (!device) {
                            return "";
                        }
                        const parts = [device.label];
                        if (device.connected) {
                            parts.push(qsTr("Connecté"));
                        } else if (device.blocked) {
                            parts.push(qsTr("Bloqué"));
                        } else if (!device.paired) {
                            parts.push(qsTr("Non appairé"));
                        }
                        if (device.battery !== null && device.connected) {
                            parts.push(qsTr("batterie %1 %").arg(device.battery));
                        }
                        return parts.join(" · ");
                    }
                }
            }

            RowLayout {
                Layout.alignment: Qt.AlignHCenter
                spacing: Theme.spacingSm

                PillButton {
                    primary: !(root.device?.connected ?? false)
                    busy: root.busy
                    enabled: !root.busy && !(root.device?.blocked ?? true)
                    text: root.device?.connected ? qsTr("Déconnecter")
                        : root.device?.paired ? qsTr("Connecter") : qsTr("Appairer")
                    onClicked: {
                        const device = root.device;
                        const action = device.connected ? "disconnect" : device.paired ? "connect" : "pair";
                        Agent.request(action, { device: device.path });
                    }
                }
                PillButton {
                    visible: (root.device?.receivesFiles ?? false) && (root.device?.paired ?? false)
                    glyph: Glyphs.send
                    text: qsTr("Envoyer des fichiers")
                    onClicked: files.open()
                }
            }

            // --- Son ---------------------------------------------------------------------
            Section {
                visible: (root.device?.audio?.profiles.length ?? 0) > 0
                title: qsTr("Son")

                Repeater {
                    model: root.device?.audio?.profiles ?? []

                    AbstractButton {
                        id: profile

                        required property var modelData
                        readonly property bool current: modelData.name === root.device?.audio?.active

                        Layout.fillWidth: true
                        implicitHeight: 38
                        focusPolicy: Qt.StrongFocus
                        hoverEnabled: true
                        Accessible.role: Accessible.RadioButton
                        Accessible.name: modelData.label
                        Accessible.checked: current
                        onClicked: Agent.request("audio-profile", { device: root.device.path, profile: modelData.name })

                        HoverHandler { cursorShape: Qt.PointingHandCursor }

                        background: Rectangle {
                            radius: Theme.radiusSmall
                            color: profile.pressed ? Theme.active : profile.hovered ? Theme.hover : "transparent"
                            border.width: profile.visualFocus ? 2 : 0
                            border.color: Theme.accent

                            SelectionLens {
                                anchors.fill: parent
                                radius: Theme.radiusSmall
                                shown: profile.current
                            }
                        }
                        contentItem: RowLayout {
                            UiText {
                                Layout.fillWidth: true
                                Layout.leftMargin: Theme.spacingMd
                                text: profile.modelData.label
                                secondary: !profile.current
                            }
                            Glyph {
                                Layout.rightMargin: Theme.spacingSm
                                visible: profile.current
                                size: 14
                                text: Glyphs.check
                                color: Theme.accent
                            }
                        }
                    }
                }
            }

            // --- Autorisations -------------------------------------------------------------
            Section {
                visible: root.device?.paired || root.device?.blocked || false
                title: qsTr("Autorisations")

                SettingRow {
                    Layout.fillWidth: true
                    Layout.margins: Theme.spacingSm
                    title: qsTr("Appareil de confiance")
                    detail: qsTr("Il se connecte et utilise ses services sans demander.")
                    checked: root.device?.trusted ?? false
                    onToggled: Agent.request("trust", { device: root.device.path, on: !checked })
                }
                SettingRow {
                    Layout.fillWidth: true
                    Layout.margins: Theme.spacingSm
                    title: qsTr("Bloquer")
                    detail: qsTr("Toute connexion de cet appareil est refusée.")
                    checked: root.device?.blocked ?? false
                    onToggled: Agent.request("block", { device: root.device.path, on: !checked })
                }
            }

            // --- Informations --------------------------------------------------------------
            Section {
                title: qsTr("Informations")

                Repeater {
                    model: {
                        const device = root.device;
                        if (!device) {
                            return [];
                        }
                        const rows = [[qsTr("Adresse"), device.address]];
                        if (device.rssi !== null) {
                            rows.push([qsTr("Signal"), qsTr("%1 dBm").arg(device.rssi)]);
                        }
                        if (device.services.length > 0) {
                            rows.push([qsTr("Services"), device.services.join("\n")]);
                        }
                        return rows;
                    }

                    RowLayout {
                        id: info
                        required property var modelData
                        Layout.fillWidth: true
                        Layout.margins: Theme.spacingSm
                        spacing: Theme.spacingLg

                        UiText {
                            Layout.alignment: Qt.AlignTop
                            Layout.preferredWidth: 80
                            text: info.modelData[0]
                            secondary: true
                        }
                        UiText {
                            Layout.fillWidth: true
                            text: info.modelData[1]
                            wrapMode: Text.Wrap
                            lineHeight: 1.2
                        }
                    }
                }
            }

            // Oublier demande une confirmation : l'appareil devra être appairé de nouveau.
            RowLayout {
                visible: root.device?.paired ?? false
                Layout.alignment: Qt.AlignHCenter
                spacing: Theme.spacingSm

                PillButton {
                    danger: true
                    glyph: Glyphs.remove
                    text: root.confirming ? qsTr("Confirmer l'oubli") : qsTr("Oublier cet appareil")
                    onClicked: {
                        if (!root.confirming) {
                            root.confirming = true;
                            return;
                        }
                        root.confirming = false;
                        Agent.request("forget", { device: root.device.path });
                        root.closed();
                    }
                }
                PillButton {
                    visible: root.confirming
                    text: qsTr("Annuler")
                    onClicked: root.confirming = false
                }
            }
        }
    }

    FileDialog {
        id: files
        title: qsTr("Envoyer à %1").arg(root.device?.name ?? "")
        fileMode: FileDialog.OpenFiles
        onAccepted: root.send(selectedFiles)
    }

    component Section: ColumnLayout {
        id: section

        property string title: ""
        default property alias content: body.data

        Layout.fillWidth: true
        spacing: Theme.spacingSm

        UiText {
            Layout.leftMargin: Theme.spacingXs
            text: section.title
            secondary: true
            font.pixelSize: Theme.fontSizeTiny
            font.weight: Font.Medium
            Accessible.role: Accessible.Heading
        }
        Rectangle {
            Layout.fillWidth: true
            implicitHeight: body.implicitHeight + 2 * Theme.spacingXs
            radius: Theme.radiusMedium
            color: Theme.fillSubtle
            border.width: 1
            border.color: Theme.fillSubtleEdge

            ColumnLayout {
                id: body
                x: Theme.spacingXs
                y: Theme.spacingXs
                width: parent.width - 2 * Theme.spacingXs
                spacing: 0
            }
        }
    }
}
