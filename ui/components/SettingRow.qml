import QtQuick
import QtQuick.Layouts
import "../theme"

// Réglage : un intitulé, une explication, un interrupteur.
RowLayout {
    id: root

    property string title: ""
    property string detail: ""
    property bool checked: false

    signal toggled()

    spacing: Theme.spacingMd

    ColumnLayout {
        Layout.fillWidth: true
        spacing: 2

        UiText {
            Layout.fillWidth: true
            text: root.title
            font.pixelSize: Theme.fontSizeRegular
        }
        UiText {
            Layout.fillWidth: true
            text: root.detail
            secondary: true
            font.pixelSize: Theme.fontSizeTiny
            wrapMode: Text.Wrap
        }
    }

    GlassSwitch {
        Layout.alignment: Qt.AlignVCenter
        checked: root.checked
        Accessible.name: root.title
        onToggled: root.toggled()
    }
}
