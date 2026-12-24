pragma Singleton
import QtQuick
import Quickshell

// Verre noir : mêmes valeurs que le thème « Verre » de hdg-hyprland, pour que la fenêtre se fonde
// dans le shell. Aucune couleur ni dimension n'est écrite ailleurs.
Singleton {
    id: root

    // --- Matière -----------------------------------------------------------------------
    // Le flou vient du compositeur. Sans lui, HDG_BLUETOOTH_OPAQUE=1 rend le fond plein.
    readonly property bool opaque: Quickshell.env("HDG_BLUETOOTH_OPAQUE") === "1"
    readonly property color glass: opaque ? "#0a0c10" : Qt.rgba(10 / 255, 12 / 255, 16 / 255, 0.64)
    // Plaque posée par-dessus la fenêtre : le contenu qu'elle couvre ne doit plus gêner la lecture.
    readonly property color plate: Qt.rgba(16 / 255, 19 / 255, 24 / 255, 0.97)
    readonly property color rim: Qt.rgba(1, 1, 1, 0.10)
    readonly property color rimHighlight: Qt.rgba(1, 1, 1, 0.28)
    readonly property color lensEdge: Qt.rgba(1, 1, 1, 0.42)
    readonly property color hover: Qt.rgba(1, 1, 1, 0.07)
    readonly property color active: Qt.rgba(1, 1, 1, 0.13)
    readonly property color fillSubtle: Qt.rgba(1, 1, 1, 0.025)
    readonly property color fillSubtleEdge: Qt.rgba(1, 1, 1, 0.07)
    readonly property color scrim: Qt.rgba(0, 0, 0, 0.55)

    // --- Texte -------------------------------------------------------------------------
    readonly property color textPrimary: "#eef1f4"
    readonly property color textSecondary: Qt.rgba(235 / 255, 240 / 255, 245 / 255, 0.62)
    readonly property color textDisabled: Qt.rgba(235 / 255, 240 / 255, 245 / 255, 0.38)

    // --- Accent et états ---------------------------------------------------------------
    readonly property color accent: "#9fb6c6"
    readonly property color accentInk: "#0a0e11"
    readonly property color danger: "#e8928c"
    readonly property color warning: "#e2bd8f"
    readonly property color success: "#9fcbb0"

    function withAlpha(c, a) {
        return Qt.rgba(c.r, c.g, c.b, a);
    }

    // --- Typographie -------------------------------------------------------------------
    readonly property string fontFamily: "Inter"
    readonly property string iconFontFamily: "JetBrainsMono Nerd Font"
    readonly property string monoFontFamily: "JetBrainsMono Nerd Font"
    readonly property int fontSizeMicro: 11
    readonly property int fontSizeTiny: 12
    readonly property int fontSizeSmall: 13
    readonly property int fontSizeRegular: 14
    readonly property int fontSizeMedium: 16
    readonly property int fontSizeLarge: 18
    readonly property int fontSizeHeader: 20
    readonly property int fontSizeTitle: 24

    // --- Espacements -------------------------------------------------------------------
    readonly property int spacingXs: 4
    readonly property int spacingSm: 8
    readonly property int spacingMd: 12
    readonly property int spacingLg: 16
    readonly property int spacingXl: 24

    // --- Rayons ------------------------------------------------------------------------
    readonly property real radiusSmall: 9
    readonly property real radiusMedium: 14
    readonly property real radiusLarge: 22

    // --- Mouvement ---------------------------------------------------------------------
    readonly property int animDurationFast: 140
    readonly property int animDurationSlow: 240
    readonly property int easingType: Easing.OutCubic
}
