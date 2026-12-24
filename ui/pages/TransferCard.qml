import QtQuick
import QtQuick.Layouts
import "../components"
import "../services"
import "../theme"

// Dernier transfert de fichier, avec sa progression.
Rectangle {
    id: root

    property var transfer: null
    property int others: 0
    // Dernier état connu : la carte reste remplie pendant qu'elle disparaît.
    property var shown: null
    readonly property bool active: shown !== null && (shown.status === "active" || shown.status === "waiting")
    readonly property real ratio: shown !== null && shown.size > 0 ? Math.min(1, shown.done / shown.size) : 0

    onTransferChanged: if (transfer !== null) shown = transfer

    function size(bytes) {
        const units = [qsTr("o"), qsTr("Kio"), qsTr("Mio"), qsTr("Gio")];
        let unit = 0;
        while (bytes >= 1000 && unit < units.length - 1) {
            bytes /= 1024;
            unit++;
        }
        return Number(bytes).toLocaleString(Qt.locale(), "f", unit > 0 && bytes < 10 ? 1 : 0) + " " + units[unit];
    }

    implicitHeight: content.implicitHeight + 2 * Theme.spacingMd
    radius: Theme.radiusMedium
    color: Theme.fillSubtle

    ColumnLayout {
        id: content
        x: Theme.spacingMd
        y: Theme.spacingMd
        width: parent.width - 2 * Theme.spacingMd
        spacing: Theme.spacingSm

        RowLayout {
            Layout.fillWidth: true
            spacing: Theme.spacingMd

            Glyph {
                text: root.shown?.incoming ? Glyphs.receive : Glyphs.send
                color: root.shown?.status === "done" ? Theme.success
                    : root.shown?.status === "failed" ? Theme.danger : Theme.accent
            }
            ColumnLayout {
                Layout.fillWidth: true
                spacing: 1

                UiText {
                    Layout.fillWidth: true
                    text: root.shown?.file ?? ""
                    font.weight: Font.Medium
                    elide: Text.ElideMiddle
                }
                UiText {
                    Layout.fillWidth: true
                    secondary: true
                    font.pixelSize: Theme.fontSizeTiny
                    font.features: ({ tnum: 1 })
                    text: {
                        const t = root.shown;
                        if (t === null) {
                            return "";
                        }
                        const parts = [t.incoming ? qsTr("De %1").arg(t.name) : qsTr("Vers %1").arg(t.name)];
                        parts.push({
                            waiting: qsTr("en attente"),
                            active: qsTr("%1 sur %2").arg(root.size(t.done)).arg(root.size(t.size)),
                            done: t.incoming ? qsTr("reçu") : qsTr("envoyé"),
                            failed: t.error ?? qsTr("échec"),
                            cancelled: qsTr("annulé")
                        }[t.status]);
                        if (root.others > 0) {
                            parts.push(root.others === 1 ? qsTr("1 autre") : qsTr("%1 autres").arg(root.others));
                        }
                        return parts.join(" · ");
                    }
                }
            }
            IconButton {
                visible: root.shown?.incoming === true && root.shown?.status === "done"
                glyph: Glyphs.open
                text: qsTr("Ouvrir")
                onClicked: Agent.request("open-transfer", { transfer: root.shown.id })
            }
            IconButton {
                glyph: Glyphs.close
                text: root.active ? qsTr("Annuler") : qsTr("Effacer")
                onClicked: {
                    if (root.active) {
                        Agent.request("cancel-transfer", { transfer: root.shown.id });
                    } else {
                        Agent.request("clear-transfers");
                    }
                }
            }
        }

        Rectangle {
            visible: root.active
            Layout.fillWidth: true
            implicitHeight: 4
            radius: 2
            color: Theme.rim
            Accessible.role: Accessible.ProgressBar
            Accessible.name: qsTr("%1 %").arg(Math.round(root.ratio * 100))

            Rectangle {
                width: parent.width * root.ratio
                height: parent.height
                radius: 2
                color: Theme.accent

                Behavior on width { NumberAnimation { duration: 200; easing.type: Theme.easingType } }
            }
        }
    }

    GlassRim {
        anchors.fill: parent
        radius: parent.radius
        highlight: Theme.rim
        edge: Theme.fillSubtleEdge
    }
}
