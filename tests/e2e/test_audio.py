"""Son : A2DP, volume et téléphonie avec PipeWire et WirePlumber réels."""

import asyncio

import pytest
from session import AudioSession
from bench import Headset, until


@pytest.fixture
def audio(client, loop):
    session = AudioSession()
    yield loop.run_until_complete(session.start())
    session.close()


async def paired(client, headset) -> str:
    path = await client.discover(headset.address)
    await client.device(path, "Pair")
    return path


async def transport(client, path) -> str:
    return (await until(lambda: client.children(path, "MediaTransport1"), "transport audio"))[0]


async def test_headset_plays_sound(client, audio, peers):
    headset = await peers(Headset)
    path = await paired(client, headset)
    fd = await transport(client, path)
    assert client.props(fd, "MediaTransport1")["State"] == "idle"
    assert client.children(path, "MediaEndpoint1")

    sink = await until(lambda: audio.node("Audio/Sink"), "sortie PipeWire")
    await audio.play(sink["id"])
    assert headset.packets > 10
    assert (fd, "org.bluez.MediaTransport1", {"State": "active"}) in client.signals


async def test_volume_both_ways(client, audio, peers):
    headset = await peers(Headset, handsfree=False)
    path = await paired(client, headset)
    fd = await transport(client, path)
    await until(lambda: client.props(fd, "MediaTransport1").get("Volume") == 60, "volume du casque lu")
    sink = await until(lambda: audio.node("Audio/Sink"), "sortie PipeWire")
    playing = asyncio.ensure_future(audio.play(sink["id"], 6))
    await until(lambda: headset.packets, "lecture")
    await audio.output("wpctl", "set-volume", str(sink["id"]), "0.5")
    await until(lambda: headset.volume.volume not in (0, 60, 127), "volume transmis au casque")
    headset.volume.volume = 100
    headset.remote.notify_volume_changed(100)
    await until(lambda: client.props(fd, "MediaTransport1").get("Volume") == 100, "volume du casque suivi")
    await playing


async def test_telephony_and_battery(client, audio, peers):
    headset = await peers(Headset)
    path = await paired(client, headset)
    await until(lambda: headset.hf, "canal mains libres ouvert")
    card = await until(audio.card, "carte PipeWire")
    profiles = [p["name"] for p in card["info"]["params"]["EnumProfile"]]
    assert any(p.startswith("headset-head-unit") for p in profiles), profiles
    # Indicateur HFP 2 : batterie. PipeWire la publie par BatteryProviderManager1.
    await headset.hf.execute_command("AT+BIEV=2,73")
    await until(lambda: client.props(path, "Battery1").get("Percentage") == 73, "batterie")


async def test_codec_switch(client, audio, peers):
    headset = await peers(Headset, handsfree=False)
    path = await paired(client, headset)
    first = await transport(client, path)
    card = await until(audio.card, "carte PipeWire")
    profiles = {p["name"]: p["index"] for p in card["info"]["params"]["EnumProfile"]}
    current = card["info"]["params"]["Profile"][0]["name"]
    other = next(name for name in profiles if name.startswith("a2dp-sink") and name != current)
    await audio.output("wpctl", "set-profile", str(card["id"]), str(profiles[other]))
    second = await until(
        lambda: [p for p in client.children(path, "MediaTransport1") if p != first], "nouveau transport"
    )
    sink = await until(lambda: audio.node("Audio/Sink"), "sortie PipeWire")
    headset.packets = 0
    await audio.play(sink["id"])
    assert headset.packets > 10 and client.children(path, "MediaTransport1") == second


async def test_audio_returns_after_pipewire_crash(client, audio, peers):
    headset = await peers(Headset)
    path = await paired(client, headset)
    first = await transport(client, path)
    audio.restart("wireplumber")
    await until(lambda: first not in client.children(path, "MediaTransport1"), "transport retiré")
    await transport(client, path)
    assert client.props(path)["Connected"]
