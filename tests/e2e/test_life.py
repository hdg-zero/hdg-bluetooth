"""La vie d'un poste : coupures, réveils, retraits, télécommande et passage depuis BlueZ."""

import asyncio
import contextlib
import subprocess

import pytest
from session import AudioSession
from bench import ADAPTER, Agent, BusError, Client, Daemon, Headset, until
from bumble import avc
from test_audio import paired, transport
from test_input import Keys, node

A2DP_SOURCE = "0000110a-0000-1000-8000-00805f9b34fb"
Key = avc.PassThroughFrame.OperationId


@pytest.fixture
def audio(client, loop):
    session = AudioSession()
    yield loop.run_until_complete(session.start())
    session.close()


async def test_headset_calls_back(client, audio, peers):
    """Un casque rallumé se connecte seul : le son revient sans action."""
    headset = await peers(Headset, handsfree=False)
    path = await paired(client, headset)
    await transport(client, path)
    await headset.connections[0].disconnect()
    await until(lambda: not client.props(path)["Connected"], "déconnexion")
    assert not client.children(path, "MediaTransport1")
    await headset.call_host()
    await transport(client, path)
    await until(lambda: client.props(path)["ServicesResolved"], "services complétés")


async def test_power_cycle_reconnects(client, audio, peers):
    headset = await peers(Headset, handsfree=False)
    path = await paired(client, headset)
    await transport(client, path)
    await client.set(ADAPTER, "Adapter1", "Powered", "b", False)
    await until(lambda: not client.props(path)["Connected"], "déconnexion")
    await client.set(ADAPTER, "Adapter1", "Powered", "b", True)
    await transport(client, path)


async def test_controller_replugged(air, client, peers):
    """Retirer la clé USB retire l'adaptateur ; la rebrancher le rend avec ses appareils."""
    headset = await peers(Headset, handsfree=False)
    path = await client.discover(headset.address)
    await client.device(path, "Pair")
    await client.set(path, "Device1", "Alias", "s", "Salon")
    await headset.stop()
    air.unplug()
    await until(lambda: ADAPTER not in client.objects, "adaptateur retiré")
    assert path not in client.objects
    air.start()
    await until(lambda: client.props(ADAPTER, "Adapter1").get("Powered"), "adaptateur revenu")
    assert client.props(path)["Alias"] == "Salon" and client.props(path)["Paired"]


async def test_remote_control(client, audio, peers):
    headset = await peers(Headset, handsfree=False)
    path = await paired(client, headset)
    await transport(client, path)

    await until(lambda: headset.remote.avctp_protocol, "télécommande")
    await headset.press(Key.FORWARD)
    keys = Keys(await until(lambda: node(headset.NAME), "touches multimédias"))
    await headset.press(Key.PAUSE)
    await until(lambda: (201, 1) in keys.events and (201, 0) in keys.events, "touche pause")
    keys.close()


async def test_import_from_bluez(air, peers):
    """Un appareil appairé sous bluetoothd se connecte sous hdg-bluetooth sans nouvel appairage."""
    process = subprocess.Popen(["/usr/lib/bluetooth/bluetoothd", "-n"])
    try:
        client = await Client.connect()

        async def ready():
            with contextlib.suppress(BusError):
                await client.load()
            return ADAPTER in client.objects

        await until(ready, "bluetoothd")
        await client.set(ADAPTER, "Adapter1", "Powered", "b", True)
        await Agent().register(client)  # sans agent, bluetoothd ne garde pas les clés
        headset = await peers(Headset, handsfree=False)
        path = await client.discover(headset.address)
        await client.device(path, "Pair")
        await client.set(path, "Device1", "Trusted", "b", True)
        await client.set(path, "Device1", "Alias", "s", "Repris")
        await asyncio.sleep(1)
        client.bus.disconnect()
    finally:
        process.terminate()
        process.wait()
    await until(lambda: not headset.connections, "déconnexion")

    daemon = Daemon(imports="/var/lib/bluetooth")
    client = await daemon.start()
    device = client.props(path)
    assert device["Alias"] == "Repris" and device["Paired"] and device["Trusted"]
    assert "0000110b-0000-1000-8000-00805f9b34fb" in device["UUIDs"]
    audio = await AudioSession().start()
    await until(lambda: A2DP_SOURCE in client.props(ADAPTER, "Adapter1")["UUIDs"], "PipeWire")
    await client.device(path, "Connect")
    await transport(client, path)
    assert headset.connections[0].is_encrypted
    audio.close()
    client.bus.disconnect()
    assert await daemon.stop() == 0
