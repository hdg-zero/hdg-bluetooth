pragma Singleton
import QtQuick

// Pictogrammes Material Design de la Nerd Font, par nom.
QtObject {
    readonly property string bluetooth: "\u{F00AF}"
    readonly property string bluetoothOff: "\u{F00B2}"
    readonly property string bluetoothConnect: "\u{F00B1}"
    readonly property string search: "\u{F0349}"
    readonly property string visible: "\u{F0208}"
    readonly property string back: "\u{F0141}"
    readonly property string forward: "\u{F0142}"
    readonly property string close: "\u{F0156}"
    readonly property string edit: "\u{F03EB}"
    readonly property string check: "\u{F012C}"
    readonly property string send: "\u{F0552}"
    readonly property string receive: "\u{F01DA}"
    readonly property string open: "\u{F03CC}"
    readonly property string remove: "\u{F01B4}"
    readonly property string warning: "\u{F0026}"
    readonly property string lock: "\u{F033E}"
    readonly property string blocked: "\u{F00AD}"
    readonly property string offline: "\u{F0425}"

    readonly property var kinds: ({
        headset: "\u{F02CB}",
        speaker: "\u{F04C3}",
        phone: "\u{F011C}",
        computer: "\u{F0322}",
        keyboard: "\u{F030C}",
        mouse: "\u{F037D}",
        tablet: "\u{F04F7}",
        gamepad: "\u{F0297}",
        watch: "\u{F0589}",
        camera: "\u{F0100}",
        printer: "\u{F042A}",
        other: "\u{F00AF}"
    })

    // Pile verticale par paliers de 10 %.
    function battery(level) {
        const step = Math.max(1, Math.min(10, Math.round(level / 10)));
        return step === 10 ? "\u{F0079}" : String.fromCodePoint(0xF0079 + step);
    }

    // Force du signal, sur quatre niveaux.
    function signal(rssi) {
        return rssi > -60 ? "\u{F0928}" : rssi > -72 ? "\u{F0925}" : rssi > -84 ? "\u{F0922}" : "\u{F091F}";
    }
}
