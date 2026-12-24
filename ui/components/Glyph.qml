import QtQuick
import "../theme"

// Pictogramme de la Nerd Font, centré dans un carré de taille fixe : les glyphes ont des largeurs inégales.
Item {
    id: root

    property string text: ""
    property int size: Theme.fontSizeMedium
    property color color: Theme.textSecondary

    implicitWidth: Math.ceil(size * 1.3)
    implicitHeight: implicitWidth
    Accessible.ignored: true

    Text {
        anchors.centerIn: parent
        text: root.text
        color: root.color
        font.family: Theme.iconFontFamily
        font.pixelSize: root.size
        textFormat: Text.PlainText

        Behavior on color {
            ColorAnimation { duration: Theme.animDurationFast; easing.type: Theme.easingType }
        }
    }
}
