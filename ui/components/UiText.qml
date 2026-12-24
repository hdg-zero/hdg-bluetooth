import QtQuick
import "../theme"

// Texte de l'interface.
Text {
    property bool secondary: false

    color: secondary ? Theme.textSecondary : Theme.textPrimary
    font.family: Theme.fontFamily
    font.pixelSize: Theme.fontSizeSmall
    elide: Text.ElideRight
    // Les noms viennent des appareils : jamais de balisage.
    textFormat: Text.PlainText
}
