"""Claviers BR/EDR et LE jusqu'au périphérique d'entrée du noyau."""

import asyncio
import re
import struct
from pathlib import Path

from bench import ADAPTER, Agent, Impostor, Keyboard, LeKeyboard, until

EVENT = struct.Struct("llHHi")
KEY_A, USAGE_A, EV_KEY, EV_LED, LED_CAPSL = 30, 4, 1, 17, 1


def node(name: str) -> Path | None:
    """Fichier `/dev/input/event*` du périphérique qui porte ce nom."""
    for block in Path("/proc/bus/input/devices").read_text().split("\n\n"):
        if f'Name="{name}' in block and (found := re.search(r"event\d+", block)):
            return Path("/dev/input") / found[0]
    return None


class Keys:
    """Touches reçues par le noyau."""

    def __init__(self, path: Path):
        self.file = open(path, "r+b", buffering=0)
        self.events: list[tuple[int, int]] = []
        asyncio.get_running_loop().add_reader(self.file, self._read)

    def _read(self):
        try:
            data = self.file.read(EVENT.size * 64) or b""
        except OSError:  # périphérique retiré
            asyncio.get_running_loop().remove_reader(self.file)
            return
        self.events += [(code, value) for _, _, kind, code, value in EVENT.iter_unpack(data) if kind == EV_KEY]

    def caps_lock(self, on: bool):
        self.file.write(EVENT.pack(0, 0, EV_LED, LED_CAPSL, on) + EVENT.pack(0, 0, 0, 0, 0))

    def close(self):
        asyncio.get_running_loop().remove_reader(self.file)
        self.file.close()


async def test_classic_keyboard(client, peers):
    keyboard = await peers(Keyboard)
    path = await client.discover(keyboard.address)
    await client.device(path, "Pair")
    device = await until(lambda: node(keyboard.NAME), "périphérique d'entrée")
    assert client.props(path)["Icon"] == "input-keyboard"
    keys = Keys(device)
    keyboard.type(USAGE_A)
    await until(lambda: keys.events == [(KEY_A, 1), (KEY_A, 0)], "touche reçue")
    keys.close()

    await client.device(path, "Disconnect")
    await until(lambda: not node(keyboard.NAME), "périphérique retiré")
    assert not client.props(path)["Connected"]


async def test_classic_keyboard_comes_back(client, peers):
    """Un clavier qui se réveille se connecte de lui-même, sans question."""
    keyboard = await peers(Keyboard)
    path = await client.discover(keyboard.address)
    await client.device(path, "Pair")
    await until(lambda: node(keyboard.NAME), "périphérique d'entrée")
    await keyboard.connections[0].disconnect()
    await until(lambda: not client.props(path)["Connected"], "déconnexion")

    await keyboard.call_host()
    await keyboard.hid.connect_control_channel()
    await keyboard.hid.connect_interrupt_channel()
    keys = Keys(await until(lambda: node(keyboard.NAME), "périphérique d'entrée revenu"))
    keyboard.type(USAGE_A)
    await until(lambda: (KEY_A, 1) in keys.events, "touche reçue")
    keys.close()


async def test_le_keyboard(client, peers):
    keyboard = await peers(LeKeyboard)
    await Agent().register(client, "NoInputNoOutput")
    path = await client.discover(keyboard.address)
    await client.device(path, "Pair")
    device = await until(lambda: node(keyboard.NAME), "périphérique d'entrée")
    await until(lambda: client.props(path, "Battery1").get("Percentage") == 87, "batterie")
    keys = Keys(device)
    await keyboard.type(USAGE_A)
    await until(lambda: keys.events == [(KEY_A, 1), (KEY_A, 0)], "touche reçue")
    keys.caps_lock(True)
    await until(lambda: b"\x02" in keyboard.leds, "voyant allumé")

    # Une coupure ne doit ni perdre le périphérique, ni demander d'action.
    await keyboard.connections[0].disconnect()
    await until(lambda: len(keyboard.connections) == 1 and client.props(path)["ServicesResolved"], "retour")
    keys.events.clear()

    async def typed():
        await keyboard.type(USAGE_A)
        return (KEY_A, 1) in keys.events

    await until(typed, "touche reçue par le même périphérique")
    keys.close()


async def test_le_keyboard_after_restart(daemon, client, peers):
    """Le démon relancé retrouve le clavier LE sans action."""
    keyboard = await peers(LeKeyboard)
    path = await client.discover(keyboard.address)
    await client.device(path, "Pair")
    await until(lambda: node(keyboard.NAME), "périphérique d'entrée")
    client.bus.disconnect()
    assert await daemon.stop() == 0
    await until(lambda: not node(keyboard.NAME) and not keyboard.connections, "arrêt")
    fresh = await daemon.start()
    await until(lambda: fresh.props(path)["ServicesResolved"] and node(keyboard.NAME), "retour du clavier")
    fresh.bus.disconnect()


async def test_impostor_cannot_type(client, peers):
    """Un appareil qui se fait passer pour un clavier appairé ne tape rien, et ne lui prend pas sa place."""
    keyboard = await peers(LeKeyboard)
    path = await client.discover(keyboard.address)
    await client.device(path, "Pair")
    keys = Keys(await until(lambda: node(keyboard.NAME), "périphérique d'entrée"))
    await keyboard.leave()
    await until(lambda: not client.props(path)["Connected"], "clavier éteint")

    impostor = await peers(Impostor, USAGE_A)
    await until(lambda: impostor.sent and not impostor.connections, "imposteur connecté puis écarté")
    await impostor.stop()
    assert not keys.events and client.props(path)["Paired"]

    await keyboard.start()

    async def typed():
        await keyboard.type(USAGE_A)
        return (KEY_A, 1) in keys.events

    await until(typed, "le vrai clavier écrit toujours", 60)
    keys.close()


async def test_disconnect_is_respected(client, peers):
    """Après une déconnexion demandée, un appareil LE qui s'annonce n'est pas rappelé."""
    keyboard = await peers(LeKeyboard)
    path = await client.discover(keyboard.address)
    await client.device(path, "Pair")
    await until(lambda: node(keyboard.NAME), "périphérique d'entrée")
    await client.device(path, "Disconnect")
    await until(lambda: not client.props(path)["Connected"], "déconnexion")
    await asyncio.sleep(5)
    assert not client.props(path)["Connected"] and not keyboard.connections
    await client.device(path, "Connect")
    assert client.props(path)["Connected"]
    await client.call(ADAPTER, "org.bluez.Adapter1", "RemoveDevice", "o", path)
    await until(lambda: not node(keyboard.NAME), "périphérique retiré")
