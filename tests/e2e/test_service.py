"""Le paquet installé : unités systemd confinées, politique D-Bus et cohabitation avec BlueZ."""

import asyncio
import json
import shutil
import subprocess
from pathlib import Path

import pytest
from bench import ADAPTER, Client, Headset, LeKeyboard, until
from test_input import node

STAGE = Path("/work/target/stage")


def sh(command: str) -> str:
    result = subprocess.run(command, shell=True, capture_output=True, text=True)
    assert result.returncode == 0, f"{command} : {result.stdout}{result.stderr}"
    return result.stdout.strip()


@pytest.fixture
def installed(air):
    """Installe la préparation du paquet dans l'invité, qui oublie tout en s'arrêtant."""
    assert STAGE.exists(), "préparer d'abord : make install DESTDIR=target/stage PROFILE=debug"
    shutil.copytree(STAGE, "/", dirs_exist_ok=True)
    # Sans la politique de BlueZ, c'est bien la nôtre qui est éprouvée.
    Path("/usr/share/dbus-1/system.d/bluetooth.conf").unlink(missing_ok=True)
    sh("systemctl daemon-reload && systemctl reload dbus")
    yield
    subprocess.run("systemctl disable --now hdg-bluetooth bluetooth", shell=True, capture_output=True)
    shutil.rmtree("/var/lib/hdg-bluetooth", ignore_errors=True)


async def test_confined_service(installed, peers):
    """Sous confinement complet, un clavier LE s'appaire et crée son périphérique d'entrée."""
    assert not sh("systemd-analyze verify hdg-bluetooth.service 2>&1 || :").count("hdg-bluetooth.service:")
    sh("systemctl enable --now hdg-bluetooth")
    client = await Client.connect()
    await client.load()
    await until(lambda: client.props(ADAPTER, "Adapter1").get("Powered"), "adaptateur sous tension")
    keyboard = await peers(LeKeyboard)
    path = await client.discover(keyboard.address)
    await client.device(path, "Pair")
    await until(lambda: node(keyboard.NAME), "périphérique d'entrée")
    assert Path("/var/lib/hdg-bluetooth").stat().st_mode & 0o777 == 0o700

    # Un utilisateur ordinaire peut commander le service, pas prendre sa place.
    listing = sh("setpriv --reuid=65534 --regid=65534 --clear-groups hdg-bluetooth list")
    assert keyboard.NAME in listing
    exposure = float(sh("systemd-analyze security --no-pager hdg-bluetooth | tail -1").split(":")[1].split()[0])
    assert exposure < 3, f"exposition {exposure}"
    client.bus.disconnect()


async def test_ready_when_started(installed):
    """`systemctl start` rend la main quand l'adaptateur est allumé et l'agent joignable, pas avant."""
    user = "XDG_RUNTIME_DIR=/run/user/0"
    socket = "/run/user/0/hdg-bluetooth.sock"
    powered = "busctl get-property org.bluez /org/bluez/hci0 org.bluez.Adapter1 Powered"
    sh("systemctl start user@0")
    try:
        # Dans la même commande : le moindre détour laisserait à un démarrage inachevé le temps de se terminer.
        states = [
            sh(f"systemctl start hdg-bluetooth; {powered} 2>&1 || :"),
            sh(f"{user} systemctl --user start hdg-bluetooth-agent; test -S {socket} && echo ouverte || :"),
        ]
        report = json.loads(sh(f"{user} hdg-bluetooth --json doctor || :"))
    finally:
        subprocess.run(f"{user} systemctl --user stop hdg-bluetooth-agent", shell=True, capture_output=True)
        sh("systemctl stop user@0")
    assert states == ["b true", "ouverte"]
    checks = {check["name"]: check["verdict"] for check in report}
    assert checks["Adaptateur"] == checks["Agent de session"] == "ok"


async def test_bluetoothctl(installed, peers):
    """L'outil de BlueZ commande notre démon."""
    sh("systemctl start hdg-bluetooth")
    client = await Client.connect()
    await client.load()
    await until(lambda: client.props(ADAPTER, "Adapter1").get("Powered"), "adaptateur sous tension")
    keyboard = await peers(LeKeyboard)
    path = await client.discover(keyboard.address)
    await client.device(path, "Pair")

    async def ctl(command: str) -> str:
        return await asyncio.to_thread(sh, f"timeout 20 bluetoothctl {command}")

    assert "Powered: yes" in await ctl("show")
    assert keyboard.address in await ctl("devices Paired")
    assert "Connection successful" in await ctl(f"connect {keyboard.address}")
    assert "Trusted: yes" in await ctl(f"info {keyboard.address}")
    assert "Connected: no" in await ctl(f"disconnect {keyboard.address}")
    client.bus.disconnect()


async def test_client_with_bluez(installed, peers):
    """La ligne de commande marche aussi avec le démon de BlueZ."""
    sh("systemctl start bluetooth")
    headset = await peers(Headset)

    async def run(command: str) -> str:
        return await asyncio.to_thread(sh, f"timeout 60 hdg-bluetooth {command}")

    await run("power on")
    assert headset.address in await run("--json scan --seconds 20")
    await run(f"pair {headset.address}")
    known = json.loads(await run("--json list"))
    assert [d["paired"] for d in known if d["address"] == headset.address] == [True]
    await run(f"forget {headset.address}")
    assert headset.address not in await run("--json list")


async def test_switching_with_bluez(installed):
    """BlueZ reste installé : on passe de l'un à l'autre, et un seul tourne à la fois."""
    active = lambda unit: subprocess.run(["systemctl", "is-active", "--quiet", unit]).returncode == 0
    sh("systemctl start bluetooth")
    sh("systemctl start hdg-bluetooth")
    assert active("hdg-bluetooth") and not active("bluetooth")
    sh("systemctl start bluetooth")
    await until(lambda: active("bluetooth") and not active("hdg-bluetooth"), "retour à BlueZ")
