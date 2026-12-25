"""Ligne de commande et agent de session : questions, notifications et fichiers."""

import asyncio
import json
import os

import demo_agent
import pytest
from bench import ADAPTER, Headset, Phone, until
from dbus_fast.aio import MessageBus
from dbus_fast.service import ServiceInterface, dbus_signal, method
from session import Session

CLIENT = os.environ.get("HDG_CLIENT", "/work/target/debug/hdg-bluetooth")


class Notifications(ServiceInterface):
    """Serveur de notifications qui presse un bouton choisi d'avance."""

    def __init__(self, press: str | None):
        super().__init__("org.freedesktop.Notifications")
        self.press = press
        self.shown: list[tuple[str, str, list[str]]] = []

    @method()
    def Notify(self, app: "s", replaces: "u", icon: "s", title: "s", text: "s", actions: "as", hints: "a{sv}",
               timeout: "i") -> "u":
        self.shown.append((title, text, actions))
        if self.press in actions:
            asyncio.get_running_loop().call_later(0.2, self.ActionInvoked, len(self.shown), self.press)
        return len(self.shown)

    @method()
    def CloseNotification(self, number: "u"):
        pass

    @dbus_signal()
    def ActionInvoked(self, number, action) -> "us":
        return [number, action]


class Desktop(Session):
    """Session avec l'agent et un serveur de notifications."""

    async def start(self, press: str | None = None):
        await super().start()
        self.bus = await MessageBus(self.environment["DBUS_SESSION_BUS_ADDRESS"]).connect()
        self.notifications = Notifications(press)
        self.bus.export("/org/freedesktop/Notifications", self.notifications)
        await self.bus.request_name("org.freedesktop.Notifications")
        self.run(CLIENT, "agent")
        await until((self.root / "hdg-bluetooth.sock").exists, "agent")
        return self

    def close(self):
        self.bus.disconnect()
        super().close()

    async def hdg(self, *arguments: str):
        output = await self.output(CLIENT, "--json", *arguments)
        return json.loads(output) if output.strip() else None

    async def interface(self) -> "Interface":
        interface = Interface()
        interface.reader, interface.writer = await asyncio.open_unix_connection(
            self.root / "hdg-bluetooth.sock", limit=1 << 20
        )
        interface.task = asyncio.ensure_future(interface.listen())
        await interface.ask("subscribe")
        return interface


class Interface:
    """Client de la socket, comme l'interface graphique."""

    def __init__(self):
        self.state, self.results, self.last = {}, {}, 0

    async def listen(self):
        while line := await self.reader.readline():
            message = json.loads(line)
            if message["type"] == "state":
                self.state = message["state"]
            else:
                self.results[message["id"]] = message["error"]

    def send(self, name: str, **params) -> int:
        self.last += 1
        request = {"id": self.last, "method": name} | ({"params": params} if params else {})
        self.writer.write(json.dumps(request).encode() + b"\n")
        return self.last

    async def ask(self, name: str, **params) -> str | None:
        number = self.send(name, **params)
        await until(lambda: number in self.results, name)
        return self.results[number]


@pytest.fixture
def desktop(client, loop):
    desktops = []

    async def start(press=None):
        desktops.append(await Desktop().start(press))
        return desktops[-1]

    yield start
    for desktop in desktops:
        desktop.close()


async def test_commands(client, desktop, peers):
    session = await desktop()
    headset = await peers(Headset)
    assert (await session.hdg("status"))["adapter"]["powered"]
    await session.hdg("pair", "casque")  # cherche, appaire et connecte
    [device] = await session.hdg("list")
    assert device["paired"] and device["trusted"] and device["kind"] == "headset"
    await session.hdg("rename", headset.address, "Salon")
    await session.hdg("untrust", "salon")
    device = await session.hdg("show", "Salon")
    assert device["name"] == "Salon" and not device["trusted"]
    with pytest.raises(RuntimeError, match="aucun appareil ne correspond"):
        await session.hdg("connect", "inconnu")
    await session.hdg("forget", "salon")
    assert await session.hdg("list") == []
    await session.hdg("power", "off")
    assert not client.props(ADAPTER, "Adapter1")["Powered"]
    checks = {c["name"]: c["verdict"] for c in json.loads(await session.output("sh", "-c", f"{CLIENT} --json doctor; :"))}
    assert checks["Service"] == checks["Contrôleur"] == checks["Agent de session"] == "ok"
    assert checks["Adaptateur"] == "warning"


async def test_pairing_question_in_the_interface(client, desktop, peers):
    """Un téléphone demande l'appairage : le code s'affiche, l'utilisateur confirme."""
    interface = await (await desktop()).interface()
    phone = await peers(Phone)
    path = await client.discover(phone.address)
    number = interface.send("pair", device=path)
    prompt = await until(lambda: interface.state.get("prompt"), "question")
    assert prompt["kind"] == "confirm" and len(prompt["code"]) == 6 and prompt["name"] == phone.NAME
    await interface.ask("answer", prompt=prompt["id"], accept=True)
    await until(lambda: number in interface.results, "appairage")
    # Un téléphone sans service à ouvrir est appairé sans rester connecté.
    assert client.props(path)["Paired"]
    await until(lambda: not interface.state["prompt"], "question refermée")


async def test_demo_matches_the_agent(client, desktop, peers):
    """L'agent factice, qui sert à développer l'interface, a la même forme que le vrai."""
    interface = await (await desktop()).interface()
    phone = await peers(Phone)
    path = await client.discover(phone.address)
    interface.send("pair", device=path)
    await until(lambda: interface.state.get("prompt"), "question")
    demo = demo_agent.scene("confirm")
    assert interface.state.keys() == demo.keys()
    for part in ("adapter", "prompt"):
        assert interface.state[part].keys() == demo[part].keys()
    assert interface.state["devices"][0].keys() == demo["devices"][0].keys()


async def test_scan_stops_with_the_interface(client, desktop):
    interface = await (await desktop()).interface()
    assert await interface.ask("scan", on=True) is None
    await until(lambda: client.props(ADAPTER, "Adapter1")["Discovering"], "recherche")
    interface.writer.close()
    await until(lambda: not client.props(ADAPTER, "Adapter1")["Discovering"], "recherche arrêtée")


async def test_files_both_ways(client, desktop, peers):
    session = await desktop(press="accept")
    phone = await peers(Phone)
    path = await client.discover(phone.address)
    await client.device(path, "Pair")

    content = os.urandom(20_000)
    (session.root / "été.bin").write_bytes(content)
    await session.hdg("send", "téléphone", str(session.root / "été.bin"))
    assert phone.files == {"été.bin": content}

    assert await phone.push("../photo.jpg", content) == 0xA0
    assert (session.root / "Downloads/photo.jpg").read_bytes() == content
    assert await phone.push("photo.jpg", b"autre") == 0xA0
    assert (session.root / "Downloads/photo (1).jpg").read_bytes() == b"autre"
    titles = [title for title, _, _ in session.notifications.shown]
    assert phone.NAME in titles and "photo.jpg" in titles
    assert not list((session.root / "Downloads").glob(".*"))


async def test_file_larger_than_announced(client, desktop, peers):
    """L'utilisateur accepte une taille : l'appareil ne peut pas en envoyer davantage."""
    session = await desktop(press="accept")
    phone = await peers(Phone)
    path = await client.discover(phone.address)
    await client.device(path, "Pair")
    assert await phone.push("photo.jpg", b"x" * 5000, announced=1000) == 0xC3
    interface = await session.interface()
    [transfer] = await until(lambda: interface.state.get("transfers"), "transfert")
    assert transfer["status"] == "failed" and "taille annoncée" in transfer["error"]
    assert not list((session.root / "Downloads").iterdir())


async def test_refused_files(client, desktop, peers):
    session = await desktop(press="refuse")
    phone = await peers(Phone, refuse=True)
    path = await client.discover(phone.address)
    session.notifications.press = "accept"
    await client.device(path, "Pair")
    session.notifications.press = "refuse"
    assert await phone.push("virus.exe", b"x" * 2000) == 0xC3
    assert not (session.root / "Downloads").exists()
    (session.root / "a.txt").write_text("a")
    with pytest.raises(RuntimeError, match="refusé par l'appareil"):
        await session.hdg("send", phone.address, str(session.root / "a.txt"))


async def test_agent_follows_the_daemon(daemon, client, desktop, peers):
    """Le démon redémarre : l'agent se réenregistre sans rien perdre."""
    interface = await (await desktop()).interface()
    await until(lambda: interface.state.get("running"), "état")
    for _ in range(3):  # l'ordre d'arrivée des signaux varie d'une fois à l'autre
        assert await daemon.stop() == 0
        await until(lambda: not interface.state["running"] and not interface.state["devices"], "arrêt vu")
        assert "arrêté" in await interface.ask("power", on=True)
        fresh = await daemon.start()
        await until(
            lambda: interface.state["running"] and (interface.state["adapter"] or {}).get("powered"), "retour vu"
        )
    push = "00001105-0000-1000-8000-00805f9b34fb"
    await until(lambda: push in fresh.props(ADAPTER, "Adapter1")["UUIDs"], "réception réenregistrée")
    fresh.bus.disconnect()
