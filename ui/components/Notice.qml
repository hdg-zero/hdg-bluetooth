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

    Glyph {
        Layout.alignment: Qt.AlignHCenter
        text: root.glyph
        size: 34
        color: Theme.textMuted
    }
    UiText {
        Layout.fillWidth: true
        horizontalAlignment: Text.AlignHCenter
        text: root.title
        font.pixelSize: Theme.fontSizeMedium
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
        radius: Theme.radiusControl
        color: Theme.field
        border.width: 1
        border.color: Theme.borderSubtle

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
    ActionButton {
        visible: root.action !== ""
        Layout.alignment: Qt.AlignHCenter
        primary: true
        text: root.action
        busy: root.busy
        onClicked: root.triggered()
    }
}
