pragma Singleton
import QtQuick
import Quickshell

// « Noir mat » : mêmes valeurs que hdg-disk. Le fond reste noir pur, la hiérarchie vient des bords
// et non d'aplats gris, et l'accent ne marque qu'un état ou l'action attendue.
// Aucune couleur ni dimension n'est écrite ailleurs.
Singleton {
    id: root

    // --- Matière -----------------------------------------------------------------------
    // HDG_BLUETOOTH_GLASS=1 laisse voir le bureau derrière la fenêtre ; le flou vient du compositeur.
    readonly property bool glass: Quickshell.env("HDG_BLUETOOTH_GLASS") === "1"
    readonly property color canvas: glass ? Qt.rgba(0, 0, 0, 0.7) : "#000000"
    readonly property color card: "#080a0c"
    readonly property color elevated: "#0c1013"
    readonly property color hover: "#11171c"
    readonly property color field: "#040506"
    readonly property color borderSubtle: "#1b2126"
    readonly property color borderStrong: "#2b333a"
    readonly property color borderModal: "#3c464f"
    readonly property color scrim: Qt.rgba(0, 0, 0, 0.72)

    // --- Texte -------------------------------------------------------------------------
    readonly property color textPrimary: "#eef1f4"
    readonly property color textSecondary: "#9aa6b0"
    readonly property color textMuted: "#788691"

    // --- Accent et états ---------------------------------------------------------------
    readonly property color accent: "#9fb6c6"
    readonly property color accentHover: "#b8cbd8"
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
    readonly property int fontSizeTiny: 12
    readonly property int fontSizeSmall: 13
    readonly property int fontSizeRegular: 14
    readonly property int fontSizeMedium: 16
    readonly property int fontSizeTitle: 19
    readonly property int fontSizeCode: 24

    // --- Espacements -------------------------------------------------------------------
    readonly property int spacingXs: 4
    readonly property int spacingSm: 8
    readonly property int spacingMd: 12
    readonly property int spacingLg: 16
    readonly property int spacingXl: 20

    // --- Rayons ------------------------------------------------------------------------
    readonly property real radiusSmall: 6
    readonly property real radiusControl: 9
    readonly property real radiusCard: 10
    readonly property real radiusModal: 14

    // --- Mouvement ---------------------------------------------------------------------
    readonly property int animDurationFast: 140
    readonly property int animDurationSlow: 240
    readonly property int easingType: Easing.OutCubic
}
