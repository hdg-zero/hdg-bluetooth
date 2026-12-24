"""Adaptateur, recherche, appairage et persistance."""

import asyncio
import json

import pytest
from bench import ADAPTER, DAEMON, Agent, BusError, Headset, LeKeyboard, PairingDelegate, until


async def test_adapter_properties(client):
    adapter = client.props(ADAPTER, "Adapter1")
    assert adapter["Powered"] and not adapter["Discoverable"] and adapter["Pairable"]
    await client.set(ADAPTER, "Adapter1", "Alias", "s", "Bureau")
    assert client.props(ADAPTER, "Adapter1")["Alias"] == "Bureau"
    await client.set(ADAPTER, "Adapter1", "Discoverable", "b", True)
    await until(lambda: client.props(ADAPTER, "Adapter1")["Discoverable"], "visible")
    await client.set(ADAPTER, "Adapter1", "Discoverable", "b", False)
    await until(lambda: not client.props(ADAPTER, "Adapter1")["Connectable"], "injoignable par des inconnus")
    await client.set(ADAPTER, "Adapter1", "Powered", "b", False)
    assert not client.props(ADAPTER, "Adapter1")["Powered"]
    with pytest.raises(BusError, match="NotReady"):
        await client.call(ADAPTER, "org.bluez.Adapter1", "StartDiscovery")
    await client.set(ADAPTER, "Adapter1", "Powered", "b", True)
    assert client.props(ADAPTER, "Adapter1")["Powered"]


async def test_headset_pairing_survives_restart(daemon, client, peers):
    headset = await peers(Headset, handsfree=False)
    path = await client.discover(headset.address)
    device = client.props(path)
    assert device["Icon"] == "audio-headset" and not device["Paired"]
    await until(lambda: client.props(path).get("Name") == headset.NAME, "nom lu")

    await client.device(path, "Pair")
    device = client.props(path)
    assert device["Paired"] and device["Bonded"] and device["Trusted"]
    stored = json.loads(next(daemon.state.glob("*/devices/*.json")).read_text())
    assert len(stored["link_key"]["value"]) == 32

    assert await daemon.stop() == 0
    client = await daemon.start()
    assert client.props(path)["Paired"] and client.props(path)["Name"] == headset.NAME

    await client.call(ADAPTER, "org.bluez.Adapter1", "RemoveDevice", "o", path)
    assert not client.props(path)
    assert not list(daemon.state.glob("*/devices/*.json"))


async def test_le_keyboard_passkey(client, peers):
    class Typed(LeKeyboard):
        IO = PairingDelegate.KEYBOARD_INPUT_ONLY
        typed = None

        def delegate(self):
            peer = self

            class Delegate(PairingDelegate):
                async def get_number(self):
                    return await until(lambda: peer.typed, "code affiché")

            return Delegate(self.IO)

    agent = Agent()
    await agent.register(client)
    keyboard = await peers(Typed)
    path = await client.discover(keyboard.address)
    assert client.props(path)["Icon"] == "input-keyboard"

    async def copy_code():
        shown = await until(lambda: [a for a in agent.asked if a[0] == "show-passkey"], "code demandé")
        keyboard.typed = shown[0][2]

    await asyncio.gather(client.device(path, "Pair"), copy_code())
    assert client.props(path)["Paired"]


async def test_unknown_objects_are_refused(client):
    with pytest.raises(BusError, match="UnknownObject"):
        await client.device(f"{ADAPTER}/dev_00_00_00_00_00_01", "Connect")
    with pytest.raises(BusError, match="UnknownMethod"):
        await client.call(ADAPTER, "org.bluez.Adapter1", "Nope")
    with pytest.raises(BusError, match="InvalidArguments"):
        await client.call(ADAPTER, "org.bluez.Adapter1", "RemoveDevice", "s", "x")


async def test_second_daemon_gives_up(client):
    process = await asyncio.create_subprocess_exec(
        DAEMON, "--state-dir", "/tmp/second", stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT
    )
    output, _ = await process.communicate()
    assert process.returncode == 1 and b"org.bluez est indisponible" in output
    await client.set(ADAPTER, "Adapter1", "Alias", "s", "Premier")
