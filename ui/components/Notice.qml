import QtQuick
import QtQuick.Layouts
import "../theme"

// Page vide : ce qui se passe, et l'action qui en sort.
ColumnLayout {
    id: root

    property string glyph: ""
    property string title: ""
    property string detail: ""
    // Commande à copier dans un terminal, le cas échéant.
    property string command: ""
    property string action: ""
    property bool busy: false

    signal triggered()

    spacing: Theme.spacingMd

    Rectangle {
        Layout.alignment: Qt.AlignHCenter
        implicitWidth: 88
        implicitHeight: 88
        radius: 44
        color: Theme.fillSubtle

        Glyph {
            anchors.centerIn: parent
            text: root.glyph
            size: 38
        }
        GlassRim {
            anchors.fill: parent
            radius: 44
        }
    }
    UiText {
        Layout.fillWidth: true
        horizontalAlignment: Text.AlignHCenter
        text: root.title
        font.pixelSize: Theme.fontSizeLarge
        font.weight: Font.DemiBold
        wrapMode: Text.Wrap
    }
    UiText {
        Layout.fillWidth: true
        Layout.maximumWidth: 320
        Layout.alignment: Qt.AlignHCenter
        horizontalAlignment: Text.AlignHCenter
        text: root.detail
        secondary: true
        wrapMode: Text.Wrap
        lineHeight: 1.25
    }
    Rectangle {
        visible: root.command !== ""
        Layout.alignment: Qt.AlignHCenter
        Layout.maximumWidth: root.width
        implicitWidth: command.implicitWidth + 2 * Theme.spacingMd
        implicitHeight: command.implicitHeight + 2 * Theme.spacingSm
        radius: Theme.radiusSmall
        color: Theme.fillSubtle
        border.width: 1
        border.color: Theme.fillSubtleEdge

        TextEdit {
            id: command
            anchors.centerIn: parent
            width: Math.min(implicitWidth, root.width - 2 * Theme.spacingMd)
            text: root.command
            readOnly: true
            selectByMouse: true
            wrapMode: Text.WrapAnywhere
            color: Theme.textPrimary
            selectionColor: Theme.accent
            selectedTextColor: Theme.accentInk
            font.family: Theme.monoFontFamily
            font.pixelSize: Theme.fontSizeTiny
        }
    }
    PillButton {
        visible: root.action !== ""
        Layout.alignment: Qt.AlignHCenter
        primary: true
        text: root.action
        busy: root.busy
        onClicked: root.triggered()
    }
}
