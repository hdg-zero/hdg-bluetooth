pragma Singleton
import QtQuick
import Quickshell
import Quickshell.Io

// Lien avec l'agent de session : son état complet, et les demandes qu'on lui fait.
// L'interface ne garde aucun état Bluetooth : elle affiche ce que dit l'agent.
Singleton {
    id: root

    readonly property var idle: ({
        running: false, version: null, adapter: null, devices: [], transfers: [], prompt: null
    })
    property var state: idle
    // Vrai dès le premier état reçu : évite d'afficher « arrêté » pendant la connexion.
    property bool ready: false

    readonly property var adapter: state.adapter
    readonly property bool powered: adapter !== null && adapter.powered
    readonly property var devices: state.devices
    readonly property var transfers: state.transfers
    readonly property var prompt: state.prompt
    readonly property int connectedCount: devices.filter(d => d.connected).length

    readonly property var pending: ({})
    property int lastId: 0

    signal failed(string message)

    function device(path) {
        return devices.find(d => d.path === path) ?? null;
    }

    // Envoie une demande. `done(erreur)` est appelée à la fin, avec null en cas de succès ; sans elle,
    // l'erreur est présentée à l'utilisateur.
    function request(method, params, done) {
        const id = ++lastId;
        pending[id] = done ?? null;
        if (!socket.connected) {
            finish(id, qsTr("L'agent ne répond pas"));
            return;
        }
        socket.write(JSON.stringify({ id: id, method: method, params: params ?? undefined }) + "\n");
        socket.flush();
    }

    function receive(line) {
        const message = JSON.parse(line);
        if (message.type === "state") {
            root.state = message.state;
            root.ready = true;
            return;
        }
        finish(message.id, message.error);
    }

    function finish(id, error) {
        const done = pending[id];
        delete pending[id];
        if (done) {
            done(error);
        } else if (error) {
            root.failed(error);
        }
    }

    Socket {
        id: socket
        path: Quickshell.env("XDG_RUNTIME_DIR") + "/hdg-bluetooth.sock"
        connected: true
        parser: SplitParser { onRead: line => root.receive(line) }

        onConnectedChanged: {
            if (connected) {
                root.request("subscribe");
            } else {
                root.state = root.idle;
                // Leur réponse ne viendra plus : les commandes en attente rendent la main.
                Object.keys(root.pending).forEach(id => root.finish(id, qsTr("L'agent s'est arrêté")));
                retry.start();
            }
        }
        onError: retry.start()
    }

    Timer {
        id: retry
        interval: 1000
        onTriggered: {
            root.ready = root.ready || !socket.connected;
            socket.connected = true;
        }
    }
}
