pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts
import "../components"
import "../services"
import "../theme"

// Question de l'agent, posée au-dessus du reste : code à comparer, à saisir ou à montrer, accès demandé.
Item {
    id: root

    property var question: null
    // Dernière question : la carte reste remplie pendant qu'elle s'efface.
    property var shown: null
    readonly property string kind: shown?.kind ?? ""
    readonly property bool typing: kind === "pin" || kind === "passkey"

    visible: opacity > 0
    opacity: question ? 1 : 0

    Behavior on opacity { NumberAnimation { duration: Theme.animDurationFast; easing.type: Theme.easingType } }

    onQuestionChanged: {
        if (question === null) {
            return;
        }
        if (shown === null || shown.id !== question.id) {
            field.text = "";
            (question.kind === "pin" || question.kind === "passkey" ? field : accept).forceActiveFocus();
        }
        shown = question;
    }

    function answer(accepted, always) {
        Agent.request("answer", {
            prompt: shown.id, accept: accepted, always: always ?? false, value: typing ? field.text : null
        });
    }

    Rectangle {
        anchors.fill: parent
        color: Theme.scrim
        // Rien ne doit traverser le voile.
        MouseArea { anchors.fill: parent; hoverEnabled: true }
    }

    Keys.onEscapePressed: {
        if (kind !== "show") {
            answer(false);
        } else {
            Agent.request("cancel-pairing", { device: shown.device });
        }
    }

    Rectangle {
        anchors.centerIn: parent
        width: Math.min(parent.width - 2 * Theme.spacingXl, 360)
        height: card.implicitHeight + 2 * Theme.spacingXl
        radius: Theme.radiusLarge
        color: Theme.plate
        scale: root.question ? 1 : 0.96
        Accessible.role: Accessible.Dialog
        Accessible.name: title.text

        Behavior on scale { NumberAnimation { duration: Theme.animDurationSlow; easing.type: Theme.easingType } }

        ColumnLayout {
            id: card
            x: Theme.spacingXl
            y: Theme.spacingXl
            width: parent.width - 2 * Theme.spacingXl
            spacing: Theme.spacingLg

            Glyph {
                Layout.alignment: Qt.AlignHCenter
                size: 32
                color: Theme.accent
                text: root.kind === "file" ? Glyphs.receive : root.kind === "service" ? Glyphs.lock : Glyphs.bluetoothConnect
            }

            ColumnLayout {
                Layout.fillWidth: true
                spacing: Theme.spacingXs

                UiText {
                    id: title
                    Layout.fillWidth: true
                    horizontalAlignment: Text.AlignHCenter
                    text: root.shown?.name ?? ""
                    font.pixelSize: Theme.fontSizeLarge
                    font.weight: Font.DemiBold
                }
                UiText {
                    Layout.fillWidth: true
                    horizontalAlignment: Text.AlignHCenter
                    secondary: true
                    wrapMode: Text.Wrap
                    lineHeight: 1.25
                    text: ({
                        confirm: qsTr("Ce code s'affiche-t-il aussi sur l'appareil ?"),
                        pairing: qsTr("Cet appareil demande à s'appairer."),
                        service: qsTr("Cet appareil demande l'accès à :"),
                        file: qsTr("Cet appareil envoie un fichier :"),
                        pin: qsTr("Saisissez le code de l'appareil, souvent 0000 ou 1234."),
                        passkey: qsTr("Saisissez le code affiché par l'appareil."),
                        show: qsTr("Tapez ce code sur l'appareil, puis Entrée.")
                    })[root.kind] ?? ""
                }
            }

            UiText {
                visible: text !== ""
                Layout.fillWidth: true
                horizontalAlignment: Text.AlignHCenter
                text: root.shown?.detail ?? ""
                font.pixelSize: Theme.fontSizeRegular
                font.weight: Font.Medium
                wrapMode: Text.WrapAnywhere
                maximumLineCount: 3
            }

            // Un chiffre par case ; celles déjà tapées sur l'appareil s'allument.
            Row {
                visible: root.shown !== null && root.shown.code !== null
                Layout.alignment: Qt.AlignHCenter
                spacing: 6
                Accessible.role: Accessible.StaticText
                Accessible.name: root.shown?.code ?? ""

                Repeater {
                    model: (root.shown?.code ?? "").split("")

                    Rectangle {
                        id: digit
                        required property string modelData
                        required property int index
                        readonly property bool typed: root.kind === "show" && index < root.shown.entered

                        width: 38
                        height: 48
                        radius: Theme.radiusSmall
                        color: Theme.fillSubtle
                        border.width: 1
                        border.color: Theme.fillSubtleEdge

                        SelectionLens {
                            anchors.fill: parent
                            radius: parent.radius
                            shown: digit.typed
                        }
                        UiText {
                            anchors.centerIn: parent
                            text: digit.modelData
                            font.family: Theme.monoFontFamily
                            font.pixelSize: Theme.fontSizeTitle
                            font.weight: Font.Medium
                            color: digit.typed ? Theme.accent : Theme.textPrimary
                        }
                    }
                }
            }

            TextField {
                id: field
                visible: root.typing
                Layout.fillWidth: true
                horizontalAlignment: TextInput.AlignHCenter
                maximumLength: root.kind === "passkey" ? 6 : 16
                inputMethodHints: root.kind === "passkey" ? Qt.ImhDigitsOnly : Qt.ImhNone
                validator: RegularExpressionValidator { regularExpression: root.kind === "passkey" ? /\d*/ : /.*/ }
                color: Theme.textPrimary
                selectionColor: Theme.accent
                selectedTextColor: Theme.accentInk
                font.family: Theme.monoFontFamily
                font.pixelSize: Theme.fontSizeTitle
                Accessible.name: qsTr("Code")
                onAccepted: if (text !== "") root.answer(true)
                background: Rectangle {
                    radius: Theme.radiusSmall
                    color: Theme.fillSubtle
                    border.width: field.activeFocus ? 2 : 1
                    border.color: field.activeFocus ? Theme.accent : Theme.rim
                }
            }

            RowLayout {
                Layout.alignment: Qt.AlignHCenter
                spacing: Theme.spacingSm

                PillButton {
                    text: root.kind === "show" ? qsTr("Annuler") : qsTr("Refuser")
                    onClicked: {
                        if (root.kind === "show") {
                            Agent.request("cancel-pairing", { device: root.shown.device });
                        } else {
                            root.answer(false);
                        }
                    }
                }
                PillButton {
                    visible: root.kind === "service"
                    text: qsTr("Toujours")
                    onClicked: root.answer(true, true)
                }
                PillButton {
                    id: accept
                    visible: root.kind !== "show"
                    primary: true
                    enabled: !root.typing || field.text !== ""
                    text: root.kind === "confirm" ? qsTr("Oui, c'est le même") : root.typing ? qsTr("Valider") : qsTr("Accepter")
                    onClicked: root.answer(true)
                }
            }
        }

        GlassRim {
            anchors.fill: parent
            radius: parent.radius
        }
    }
}
