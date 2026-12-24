#!/usr/bin/env python3
"""Agent factice : sert à l'interface des scènes écrites d'avance, pour la développer et la photographier.

    XDG_RUNTIME_DIR=/tmp/demo tests/ui/demo_agent.py [SCÈNE]

Les demandes de l'interface modifient la scène comme le ferait le vrai agent, sans aucun matériel.
"""

import asyncio
import json
import os
import sys
from pathlib import Path

SBC, AAC, LDAC = "Haute fidélité · SBC", "Haute fidélité · AAC", "Haute fidélité · LDAC"


def device(number, name, kind, label, **changes):
    address = f"02:00:00:00:00:{number:02X}"
    return {
        "path": f"/org/bluez/hci0/dev_{address.replace(':', '_')}", "address": address, "name": name,
        "anonymous": False, "kind": kind, "label": label, "paired": True, "connected": False, "trusted": True,
        "blocked": False, "rssi": None, "battery": None, "receivesFiles": False, "services": [], "busy": None,
        "audio": None,
    } | changes


def base():
    profiles = [("a2dp-sink-ldac", LDAC), ("a2dp-sink-aac", AAC), ("a2dp-sink-sbc", SBC),
                ("headset-head-unit", "Appel avec micro · mSBC"), ("off", "Désactivé")]
    return {
        "running": True, "version": "0.1.0", "transfers": [], "prompt": None,
        "adapter": {"path": "/org/bluez/hci0", "address": "02:00:00:00:00:00", "name": "bureau", "powered": True,
                    "discoverable": False, "discovering": False},
        "devices": [
            device(1, "Casque de salon", "headset", "Casque", connected=True, battery=72, rssi=-48,
                   services=["Sortie audio", "Mains libres (HFP)", "Télécommande (AVRCP)"],
                   audio={"active": "a2dp-sink-ldac", "profiles": [{"name": n, "label": t} for n, t in profiles]}),
            device(2, "Keychron K3", "keyboard", "Clavier", connected=True, battery=12),
            device(3, "Enceinte cuisine", "speaker", "Enceinte"),
            device(4, "Pixel 9", "phone", "Téléphone", receivesFiles=True, services=["Envoi de fichiers"]),
            device(5, "Pro Controller", "gamepad", "Manette"),
        ],
    }


def nearby():
    return [
        device(6, "MX Master 3S", "mouse", "Souris", paired=False, trusted=False, rssi=-52),
        device(7, "Galaxy Watch", "watch", "Montre", paired=False, trusted=False, rssi=-71),
        device(8, "Imprimante du bureau", "printer", "Imprimante", paired=False, trusted=False, rssi=-88),
    ]


def prompt(kind, target, **changes):
    return {"id": 1, "kind": kind, "device": target["path"], "name": target["name"], "code": None, "entered": 0,
            "detail": None} | changes


def scene(name):
    state = base()
    if name in ("scan", "confirm", "show", "pin"):
        state["devices"] += nearby()
        state["adapter"]["discovering"] = True
    match name:
        case "off":
            state["adapter"]["powered"] = False
        case "stopped":
            state |= {"running": False, "version": None, "adapter": None, "devices": []}
        case "empty":
            state["devices"] = []
        case "confirm":
            state["prompt"] = prompt("confirm", state["devices"][3], code="482915")
        case "show":
            state["prompt"] = prompt("show", state["devices"][1], code="730264", entered=3)
        case "pin":
            state["prompt"] = prompt("pin", state["devices"][5])
        case "file":
            state["prompt"] = prompt("file", state["devices"][3], detail="vacances.jpg (4,2 Mio)")
        case "transfer":
            phone = state["devices"][3]
            state["transfers"] = [
                {"id": 2, "incoming": False, "device": phone["path"], "name": phone["name"], "file": "rapport.pdf",
                 "size": 8_400_000, "done": 5_200_000, "status": "active", "error": None},
            ]
        case "busy":
            state["devices"][2]["busy"] = "connecting"
    return state


class Demo:
    def __init__(self, name):
        self.state = scene(name)
        self.writers = set()

    def publish(self):
        for writer in self.writers:
            self.send(writer, {"type": "state", "state": self.state})

    @staticmethod
    def send(writer, message):
        writer.write(json.dumps(message).encode() + b"\n")

    async def serve(self, reader, writer):
        while line := await reader.readline():
            request = json.loads(line)
            if request["method"] == "subscribe":
                self.writers.add(writer)
            error = await self.perform(request["method"], request.get("params") or {})
            self.publish()
            self.send(writer, {"type": "result", "id": request["id"], "error": error})
        self.writers.discard(writer)

    async def perform(self, method, params):
        adapter = self.state["adapter"]
        target = next((d for d in self.state["devices"] if d["path"] == params.get("device")), None)
        match method:
            case "power":
                await asyncio.sleep(0.4)
                adapter["powered"] = params["on"]
            case "discoverable":
                adapter["discoverable"] = params["on"]
            case "scan":
                known = {d["path"] for d in self.state["devices"]}
                self.state["devices"] += [d for d in nearby() if params["on"] and d["path"] not in known]
            case "connect" | "disconnect" | "pair":
                target["busy"] = method.rstrip("e") + "ing"
                self.publish()
                await asyncio.sleep(1.2)
                target |= {"busy": None, "connected": method != "disconnect", "paired": True}
                if target["kind"] == "gamepad":
                    target["connected"] = False
                    return "l'appareil ne répond pas"
            case "forget":
                self.state["devices"].remove(target)
            case "trust" | "block":
                target["trusted" if method == "trust" else "blocked"] = params["on"]
            case "rename":
                target["name"] = params["name"]
            case "audio-profile":
                target["audio"]["active"] = params["profile"]
            case "answer" | "cancel-pairing":
                self.state["prompt"] = None
            case "clear-transfers" | "cancel-transfer":
                self.state["transfers"] = []
        return None


async def main():
    socket = Path(os.environ["XDG_RUNTIME_DIR"]) / "hdg-bluetooth.sock"
    socket.unlink(missing_ok=True)
    demo = Demo(sys.argv[1] if len(sys.argv) > 1 else "scan")
    server = await asyncio.start_unix_server(demo.serve, socket)
    async with server:
        await server.serve_forever()


if __name__ == "__main__":
    asyncio.run(main())
