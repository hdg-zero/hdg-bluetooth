pragma Singleton
import QtQuick

// Pictogrammes Material Design de la Nerd Font, au trait quand la police le permet.
QtObject {
    readonly property string bluetooth: "\u{F00AF}"
    readonly property string bluetoothOff: "\u{F00B2}"
    readonly property string bluetoothConnect: "\u{F00B1}"
    readonly property string search: "\u{F0349}"
    readonly property string visible: "\u{F06D0}"
    readonly property string back: "\u{F0141}"
    readonly property string close: "\u{F0156}"
    readonly property string check: "\u{F012C}"
    readonly property string send: "\u{F011D}"
    readonly property string receive: "\u{F0120}"
    readonly property string open: "\u{F0DCF}"
    readonly property string remove: "\u{F0A7A}"
    readonly property string warning: "\u{F002A}"
    readonly property string lock: "\u{F0341}"
    readonly property string offline: "\u{F0425}"

    readonly property var kinds: ({
        headset: "\u{F02CB}",
        speaker: "\u{F04C3}",
        phone: "\u{F011C}",
        computer: "\u{F0322}",
        keyboard: "\u{F097B}",
        mouse: "\u{F037D}",
        tablet: "\u{F04F7}",
        gamepad: "\u{F0EB7}",
        watch: "\u{F0897}",
        camera: "\u{F0D5D}",
        printer: "\u{F042A}",
        other: "\u{F00AF}"
    })

    // Force du signal, sur quatre niveaux.
    function signal(rssi) {
        return rssi > -60 ? "\u{F0928}" : rssi > -72 ? "\u{F0925}" : rssi > -84 ? "\u{F0922}" : "\u{F091F}";
    }
}
