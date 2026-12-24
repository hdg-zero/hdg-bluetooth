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

    Flickable {
        id: view
        anchors.fill: parent
        contentHeight: column.implicitHeight + 2 * Theme.spacingXl
        boundsBehavior: Flickable.StopAtBounds
        clip: true
        visible: root.device !== null

        ColumnLayout {
            id: column
            x: Theme.spacingXl
            y: Theme.spacingXl
            width: view.width - 2 * Theme.spacingXl
            spacing: Theme.spacingLg

            // --- Identité --------------------------------------------------------------
            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.spacingMd

                IconButton {
                    glyph: Glyphs.back
                    text: qsTr("Retour")
                    onClicked: root.closed()
                }
                Glyph {
                    size: 24
                    text: Glyphs.kinds[root.device?.kind ?? "other"]
                    color: root.device?.connected ? Theme.accent : Theme.textSecondary
                }

                // Le nom se modifie sur place.
                TextField {
                    id: name
                    Layout.fillWidth: true
                    enabled: root.device?.paired ?? false
                    text: root.device?.name ?? ""
                    maximumLength: 80
                    leftPadding: Theme.spacingXs
                    color: Theme.textPrimary
                    selectionColor: Theme.accent
                    selectedTextColor: Theme.accentInk
                    font.family: Theme.fontFamily
                    font.pixelSize: Theme.fontSizeTitle
                    font.weight: Font.Medium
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
                        color: name.activeFocus ? Theme.field : name.hovered && name.enabled ? Theme.hover : "transparent"
                        border.width: name.activeFocus ? 1 : 0
                        border.color: Theme.accent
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
            }

            // État et mesures : ce qu'on vient vérifier.
            RowLayout {
                Layout.fillWidth: true
                spacing: Theme.spacingSm

                Badge {
                    readonly property string status: !root.device ? ""
                        : root.device.connected ? "connected"
                        : root.device.blocked ? "blocked"
                        : root.device.paired ? "paired" : "new"

                    text: ({
                        connected: qsTr("Connecté"),
                        blocked: qsTr("Bloqué"),
                        paired: qsTr("Déconnecté"),
                        new: qsTr("Non appairé")
                    })[status] ?? ""
                    tint: ({ connected: Theme.success, blocked: Theme.danger })[status] ?? Theme.textSecondary
                }
                UiText {
                    Layout.fillWidth: true
                    secondary: true
                    text: root.device?.label ?? ""
                }
                UiText {
                    visible: battery.visible
                    color: Theme.textMuted
                    text: qsTr("Batterie")
                    Accessible.ignored: true
                }
                UsageBar {
                    visible: battery.visible
                    ratio: (root.device?.battery ?? 0) / 100
                    tint: battery.color
                }
                UiText {
                    id: battery
                    visible: root.device !== null && root.device.battery !== null && root.device.connected
                    color: (root.device?.battery ?? 100) <= 15 ? Theme.danger : Theme.accent
                    font.features: ({ tnum: 1 })
                    text: qsTr("%1 %").arg(root.device?.battery ?? 0)
                    Accessible.name: qsTr("Batterie %1").arg(text)
                }
            }

            RowLayout {
                spacing: Theme.spacingSm

                ActionButton {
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
                ActionButton {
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
                            color: profile.pressed ? Theme.borderStrong : profile.hovered ? Theme.hover : "transparent"
                            border.width: profile.visualFocus ? 2 : 0
                            border.color: Theme.accent

                            ActiveMark {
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
                spacing: Theme.spacingSm

                ActionButton {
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
                ActionButton {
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
            text: section.title
            color: Theme.textMuted
            font.pixelSize: Theme.fontSizeTiny
            font.capitalization: Font.AllUppercase
            Accessible.role: Accessible.Heading
        }
        Card {
            Layout.fillWidth: true
            implicitHeight: body.implicitHeight + 2 * Theme.spacingXs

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
