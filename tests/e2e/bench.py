"""Banc d'essai : contrôleurs virtuels, démon sous test, client D-Bus et appareils simulés.

`btvirt` crée une vraie interface hci0 dans le noyau et relie les appareils simulés par Bumble au même « air ».
Le démon parle donc au noyau exactement comme avec une puce réelle.
"""

from __future__ import annotations

import asyncio
import contextlib
import os
import shutil
import socket
import struct
import subprocess
import tempfile
import time
from pathlib import Path

from bumble import a2dp, avc, avdtp, avrcp, hci, hfp, hid, rfcomm, sdp
from bumble.core import ConnectionError as BumbleConnectionError
from bumble.core import (
    BT_HIDP_PROTOCOL_ID,
    BT_HUMAN_INTERFACE_DEVICE_SERVICE,
    BT_L2CAP_PROTOCOL_ID,
    BT_RFCOMM_PROTOCOL_ID,
    UUID,
    AdvertisingData,
    PhysicalTransport,
)
from bumble.device import Device, DeviceConfiguration
from bumble.gatt import (
    GATT_BATTERY_LEVEL_CHARACTERISTIC,
    GATT_BATTERY_SERVICE,
    GATT_HID_INFORMATION_CHARACTERISTIC,
    GATT_HUMAN_INTERFACE_DEVICE_SERVICE,
    GATT_REPORT_CHARACTERISTIC,
    GATT_REPORT_MAP_CHARACTERISTIC,
    GATT_REPORT_REFERENCE_DESCRIPTOR,
    Characteristic,
    CharacteristicValue,
    Descriptor,
    Service,
)
from bumble.keys import JsonKeyStore
from bumble.pairing import PairingConfig, PairingDelegate
from bumble.transport import open_transport
from dbus_fast import BusType, Message, MessageType, Variant
from dbus_fast.aio import MessageBus
from dbus_fast.service import ServiceInterface, method

BLUEZ = "org.bluez"
ADAPTER = "/org/bluez/hci0"
HCI_DEV_NONE = 0xFFFF
PROPERTIES = "org.freedesktop.DBus.Properties"
DAEMON = os.environ.get("HDG_DAEMON", "/work/target/debug/hdg-bluetoothd")
OUT = Path(os.environ.get("HDG_OUT", "/out"))
# Sous émulation, sans KVM, tout est dix fois plus lent.
PATIENCE = 25


class BusError(Exception):
    def __init__(self, name: str, text: str):
        super().__init__(f"{name}: {text}")
        self.name = name


async def until(condition, what: str, limit: float = PATIENCE):
    """Attend qu'une condition, synchrone ou non, rende une valeur vraie."""
    deadline = time.monotonic() + limit
    while True:
        value = condition()
        if asyncio.iscoroutine(value):
            value = await value
        if value:
            return value
        if time.monotonic() > deadline:
            raise AssertionError(f"délai dépassé : {what}")
        await asyncio.sleep(0.05)


class Air:
    """Émulateur radio partagé par tous les tests."""

    def __init__(self):
        self.dir = Path(tempfile.mkdtemp(prefix="air"))
        self.log = open(OUT / "btvirt.log", "a")
        self.socket = self.dir / "bt-server-bredrle"
        self.start()

    def start(self):
        """Branche hci0. Sur une machine chargée, l'émulateur répond parfois trop tard à l'initialisation du noyau."""
        for _ in range(3):
            self.launch()
            if self.announced():
                return
            self.unplug()
        raise AssertionError("le noyau n'a pas pu initialiser hci0")

    def launch(self):
        # btvirt écrit sans précaution vers les appareils qui viennent de s'éteindre : comme Python, il doit
        # ignorer SIGPIPE, que `restore_signals` lui rendrait.
        self.process = subprocess.Popen(
            ["btvirt", "-l1", f"-s{self.dir}"],
            stdout=self.log, stderr=subprocess.STDOUT, restore_signals=False,
        )
        deadline = time.monotonic() + PATIENCE
        while not (self.socket.exists() and Path("/sys/class/bluetooth/hci0").exists()):
            assert time.monotonic() < deadline, "btvirt n'a pas démarré"
            time.sleep(0.1)

    @staticmethod
    def announced() -> bool:
        """Le noyau a-t-il fini d'initialiser hci0 ? Il ne figure qu'ensuite dans « Read Controller Index List »."""
        deadline = time.monotonic() + 10
        with socket.socket(socket.AF_BLUETOOTH, socket.SOCK_RAW, socket.BTPROTO_HCI) as control:
            control.bind((HCI_DEV_NONE, socket.HCI_CHANNEL_CONTROL))
            control.settimeout(1)
            while time.monotonic() < deadline:
                control.send(struct.pack("<HHH", 0x0003, HCI_DEV_NONE, 0))
                with contextlib.suppress(TimeoutError):
                    reply = control.recv(1024)
                    # « Command Complete » : événement, contrôleur, taille, commande, état, nombre de contrôleurs.
                    if len(reply) >= 11 and struct.unpack_from("<HHHHBH", reply)[5]:
                        return True
                time.sleep(0.1)
        return False

    def close(self):
        assert self.process.poll() is None, f"btvirt s'est arrêté : {self.process.returncode}"
        self.unplug()

    def unplug(self):
        """Fait disparaître hci0, comme une clé USB qu'on retire."""
        self.process.terminate()
        self.process.wait(PATIENCE)
        self.socket.unlink(missing_ok=True)


class Client:
    """Client D-Bus qui tient à jour les objets du démon."""

    def __init__(self, bus: MessageBus):
        self.bus = bus
        self.objects: dict[str, dict[str, dict]] = {}
        self.signals: list[tuple[str, str, dict]] = []
        self.snapshot = 0

    @classmethod
    async def connect(cls) -> Client:
        bus = await MessageBus(bus_type=BusType.SYSTEM, negotiate_unix_fd=True).connect()
        client = cls(bus)
        bus.add_message_handler(client._on_message)
        for rule in (f"type='signal',sender='{BLUEZ}'",):
            await client._bus_call("AddMatch", "s", [rule])
        return client

    async def _bus_call(self, member, signature, body):
        name = "org.freedesktop.DBus"
        return await self.bus.call(
            Message(destination=name, path="/org/freedesktop/DBus", interface=name, member=member,
                    signature=signature, body=body)
        )

    async def load(self):
        self.snapshot = self.bus.next_serial()
        await self.call("/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", serial=self.snapshot)

    def _on_message(self, message: Message):
        # La copie s'applique à son rang : posée plus tard, elle effacerait les signaux arrivés juste après elle.
        if message.message_type is MessageType.METHOD_RETURN and message.reply_serial == self.snapshot:
            self.objects = {
                path: {name: {k: v.value for k, v in props.items()} for name, props in interfaces.items()}
                for path, interfaces in message.body[0].items()
            }
            return
        if message.message_type is not MessageType.SIGNAL or not message.path:
            return
        if message.member == "InterfacesAdded":
            path, interfaces = message.body
            known = self.objects.setdefault(path, {})
            for name, props in interfaces.items():
                known[name] = {k: v.value for k, v in props.items()}
        elif message.member == "InterfacesRemoved":
            path, names = message.body
            for name in names:
                self.objects.get(path, {}).pop(name, None)
            if not self.objects.get(path):
                self.objects.pop(path, None)
        elif message.member == "PropertiesChanged":
            name, changed, invalidated = message.body
            props = self.objects.setdefault(message.path, {}).setdefault(name, {})
            changed = {k: v.value for k, v in changed.items()}
            props.update(changed)
            for key in invalidated:
                props.pop(key, None)
            self.signals.append((message.path, name, changed))

    async def call(self, path, interface, member, signature="", *body, limit=PATIENCE * 2, serial=0):
        message = Message(destination=BLUEZ, path=path, interface=interface, member=member,
                          signature=signature, body=list(body), serial=serial)
        reply = await asyncio.wait_for(self.bus.call(message), limit)
        if reply.message_type is MessageType.ERROR:
            raise BusError(reply.error_name, reply.body[0] if reply.body else "")
        return reply.body[0] if len(reply.body) == 1 else reply.body

    async def set(self, path, interface, name, signature, value):
        await self.call(path, PROPERTIES, "Set", "ssv", f"{BLUEZ}.{interface}", name, Variant(signature, value))

    def props(self, path, interface="Device1") -> dict:
        return self.objects.get(path, {}).get(f"{BLUEZ}.{interface}", {})

    def path_of(self, address: str) -> str | None:
        """Chemin de l'appareil qui a cette adresse."""
        for path, interfaces in self.objects.items():
            if interfaces.get(f"{BLUEZ}.Device1", {}).get("Address") == address.upper():
                return path
        return None

    def children(self, path: str, interface: str) -> list[str]:
        return sorted(p for p, i in self.objects.items() if p.startswith(f"{path}/") and f"{BLUEZ}.{interface}" in i)

    async def discover(self, address: str) -> str:
        await self.call(ADAPTER, f"{BLUEZ}.Adapter1", "StartDiscovery")
        try:
            return await until(lambda: self.path_of(address), f"appareil {address} trouvé")
        finally:
            await self.call(ADAPTER, f"{BLUEZ}.Adapter1", "StopDiscovery")

    async def device(self, path: str, member: str):
        return await self.call(path, f"{BLUEZ}.Device1", member)


class Daemon:
    """Démon sous test, avec son dossier d'état."""

    def __init__(self, *options: str, imports: str = "/nonexistent"):
        self.state = Path(tempfile.mkdtemp(prefix="hdg-state"))
        self.imports = imports
        self.options = options
        self.process: asyncio.subprocess.Process | None = None

    async def start(self, powered: bool = True) -> Client:
        with open(OUT / "daemon.log", "a") as log:
            environment = {**os.environ, "RUST_LOG": "debug", "RUST_BACKTRACE": "1"}
            self.process = await asyncio.create_subprocess_exec(
                DAEMON, "--state-dir", str(self.state), "--import-dir", self.imports, *self.options,
                stdout=log, stderr=log, env=environment,
            )
        client = await Client.connect()

        async def ready():
            assert self.process.returncode is None, "le démon s'est arrêté, voir daemon.log"
            with contextlib.suppress(BusError):
                await client.load()
            return client.props(ADAPTER, "Adapter1").get("Powered", False) >= powered and ADAPTER in client.objects

        await until(ready, "adaptateur prêt")
        return client

    async def stop(self) -> int:
        if self.process.returncode is None:
            self.process.terminate()
        return await asyncio.wait_for(self.process.wait(), PATIENCE)


class Agent(ServiceInterface):
    """Agent d'appairage qui note les questions et y répond toujours de la même façon."""

    def __init__(self, passkey: int = 0, pin: str = "1234"):
        super().__init__("org.bluez.Agent1")
        self.asked: list[tuple] = []
        self.passkey, self.pin = passkey, pin

    @method()
    def Release(self):
        self.asked.append(("release",))

    @method()
    def RequestPinCode(self, device: "o") -> "s":
        self.asked.append(("pin", device))
        return self.pin

    @method()
    def DisplayPinCode(self, device: "o", pin: "s"):
        self.asked.append(("show-pin", device, pin))

    @method()
    def RequestPasskey(self, device: "o") -> "u":
        self.asked.append(("passkey", device))
        return self.passkey

    @method()
    def DisplayPasskey(self, device: "o", passkey: "u", entered: "q"):
        self.asked.append(("show-passkey", device, passkey, entered))

    @method()
    def RequestConfirmation(self, device: "o", passkey: "u"):
        self.asked.append(("confirm", device, passkey))

    @method()
    def RequestAuthorization(self, device: "o"):
        self.asked.append(("authorize", device))

    @method()
    def AuthorizeService(self, device: "o", uuid: "s"):
        self.asked.append(("service", device, uuid))

    @method()
    def Cancel(self):
        self.asked.append(("cancel",))

    async def register(self, client: Client, capability: str = "KeyboardDisplay"):
        client.bus.export("/test/agent", self)
        manager = (f"/{BLUEZ.replace('.', '/')}", f"{BLUEZ}.AgentManager1")
        await client.call(*manager, "RegisterAgent", "os", "/test/agent", capability)
        await client.call(*manager, "RequestDefaultAgent", "o", "/test/agent")


class Peer:
    """Appareil simulé, base commune."""

    NAME = "Appareil"
    CLASS = 0
    IO = PairingDelegate.NO_OUTPUT_NO_INPUT

    def __init__(self, air: Air):
        self.air = air
        self.device: Device
        self.transport = None
        self.store = Path(tempfile.mkdtemp(prefix="peer")) / "keys.json"
        self.connections = []

    def config(self) -> DeviceConfiguration:
        return DeviceConfiguration(
            name=self.NAME, class_of_device=self.CLASS, classic_enabled=True, le_enabled=False,
            irk=os.urandom(16), io_capability=self.IO,
        )

    async def start(self):
        self.transport = await open_transport(f"unix:{self.air.socket}")
        self.device = Device.from_config_with_hci(self.config(), self.transport.source, self.transport.sink)
        self.device.keystore = JsonKeyStore(None, str(self.store))
        self.device.pairing_config_factory = lambda _: PairingConfig(
            sc=True, mitm=self.IO != PairingDelegate.NO_OUTPUT_NO_INPUT, bonding=True, delegate=self.delegate()
        )
        self.device.on("connection", self._connected)
        self.prepare()
        await self.device.power_on()
        await self.announce()
        return self

    def delegate(self):
        return PairingDelegate(self.IO)

    def _connected(self, connection):
        self.connections.append(connection)
        connection.on("disconnection", lambda _: self.connections.remove(connection))

    def prepare(self):
        """Déclare les services avant la mise sous tension."""

    async def announce(self):
        await self.device.set_discoverable(True)
        await self.device.set_connectable(True)

    @property
    def address(self) -> str:
        return self.device.public_address.to_string(False)

    async def stop(self):
        if self.transport:
            with contextlib.suppress(Exception):
                await self.device.power_off()
            await self.transport.close()
            self.transport = None

    async def vanish(self):
        """Coupe la radio sans prévenir, comme une batterie vide."""
        await self.transport.close()
        self.transport = None

    async def call_host(self, address: str = "00:AA:01:00:00:00"):
        """L'appareil prend l'initiative de la connexion, avec sa clé."""
        # Une vraie puce appelle l'hôte en continu ; l'émulateur ne regarde qu'au départ s'il écoute.
        deadline = time.monotonic() + PATIENCE
        while True:
            try:
                connection = await self.device.connect(address, transport=PhysicalTransport.BR_EDR)
                break
            except BumbleConnectionError as error:
                if error.error_code != hci.HCI_PAGE_TIMEOUT_ERROR or time.monotonic() > deadline:
                    raise
            await asyncio.sleep(0.05)
        await connection.authenticate()
        await connection.encrypt()
        return connection


SBC = a2dp.SbcMediaCodecInformation


def sbc_capabilities() -> avdtp.MediaCodecCapabilities:
    return avdtp.MediaCodecCapabilities(
        media_type=avdtp.AVDTP_AUDIO_MEDIA_TYPE,
        media_codec_type=a2dp.A2DP_SBC_CODEC_TYPE,
        media_codec_information=SBC(
            sampling_frequency=SBC.SamplingFrequency.SF_48000 | SBC.SamplingFrequency.SF_44100,
            channel_mode=SBC.ChannelMode.JOINT_STEREO | SBC.ChannelMode.STEREO,
            block_length=SBC.BlockLength.BL_16 | SBC.BlockLength.BL_8,
            subbands=SBC.Subbands.S_8,
            allocation_method=SBC.AllocationMethod.LOUDNESS,
            minimum_bitpool_value=2,
            maximum_bitpool_value=53,
        ),
    )


class Volume(avrcp.Delegate):
    """Casque qui règle son volume."""

    def __init__(self):
        super().__init__(supported_events=[avrcp.EventId.VOLUME_CHANGED])
        self.volume = 60


class Headset(Peer):
    """Casque : A2DP, télécommande avec volume absolu, mains libres et batterie."""

    NAME = "Casque de test"
    CLASS = 0x240404
    HFP_CHANNEL = 3

    def __init__(self, air: Air, handsfree: bool = True):
        super().__init__(air)
        self.handsfree = handsfree
        self.packets = 0
        self.volume = Volume()
        self.remote: avrcp.Protocol | None = None
        self.hf: hfp.HfProtocol | None = None
        self.sinks: list = []

    def prepare(self):
        records = {
            0x10001: a2dp.make_audio_sink_service_sdp_records(0x10001),
            0x10002: avrcp.TargetServiceSdpRecord(0x10002).to_service_attributes(),
            0x10003: avrcp.ControllerServiceSdpRecord(0x10003).to_service_attributes(),
        }
        avdtp.Listener.for_device(self.device).on("connection", self._audio)
        self.remote = avrcp.Protocol(self.volume)
        self.remote.listen(self.device)
        if self.handsfree:
            configuration = hfp.HfConfiguration(
                supported_hf_features=[hfp.HfFeature.CODEC_NEGOTIATION, hfp.HfFeature.HF_INDICATORS,
                                       hfp.HfFeature.REMOTE_VOLUME_CONTROL],
                supported_hf_indicators=[hfp.HfIndicator.BATTERY_LEVEL],
                supported_audio_codecs=[hfp.AudioCodec.CVSD, hfp.AudioCodec.MSBC],
            )
            server = rfcomm.Server(self.device)
            channel = server.listen(lambda dlc: self._telephony(dlc, configuration), self.HFP_CHANNEL)
            records[0x10004] = hfp.make_hf_sdp_records(0x10004, channel, configuration)
        self.device.sdp_service_records = records

    def _audio(self, server):
        sink = server.add_sink(sbc_capabilities())
        sink.on("rtp_packet", self._packet)
        self.sinks.append(sink)

    def _packet(self, _packet):
        self.packets += 1

    def _telephony(self, dlc, configuration):
        self.hf = hfp.HfProtocol(dlc, configuration)
        asyncio.create_task(self.hf.run())

    async def press(self, key: avc.PassThroughFrame.OperationId):
        for pressed in (True, False):
            await self.remote.send_key_event(key, pressed)


# Huit touches mortes, un octet réservé, six touches et cinq voyants, sous l'identifiant 1.
KEYBOARD_REPORT_MAP = bytes.fromhex(
    "05010906a1018501"
    "050719e029e715002501750195088102"
    "950175088101"
    "95067508150025650507190029658100"
    "95057501150025010508190129059102"
    "950175039101"
    "c0"
)


def hid_record(handle: int) -> list[sdp.ServiceAttribute]:
    """Déclaration SDP d'un clavier, réduite à ce que la norme impose et au démarrage par le clavier."""
    element, number, flag = sdp.DataElement, sdp.DataElement.unsigned_integer_16, sdp.DataElement.boolean
    sequence, uuid = element.sequence, element.uuid

    def protocols(psm):
        return sequence([sequence([uuid(BT_L2CAP_PROTOCOL_ID), number(psm)]), sequence([uuid(BT_HIDP_PROTOCOL_ID)])])

    attributes = {
        sdp.SDP_SERVICE_RECORD_HANDLE_ATTRIBUTE_ID: element.unsigned_integer_32(handle),
        sdp.SDP_SERVICE_CLASS_ID_LIST_ATTRIBUTE_ID: sequence([uuid(BT_HUMAN_INTERFACE_DEVICE_SERVICE)]),
        sdp.SDP_PROTOCOL_DESCRIPTOR_LIST_ATTRIBUTE_ID: protocols(hid.HID_CONTROL_PSM),
        sdp.SDP_BROWSE_GROUP_LIST_ATTRIBUTE_ID: sequence([uuid(sdp.SDP_PUBLIC_BROWSE_ROOT)]),
        sdp.SDP_ADDITIONAL_PROTOCOL_DESCRIPTOR_LIST_ATTRIBUTE_ID: sequence([protocols(hid.HID_INTERRUPT_PSM)]),
        0x0201: number(0x0111),  # version de l'analyseur
        0x0202: element.unsigned_integer_8(0x40),  # clavier
        0x0203: element.unsigned_integer_8(0),
        0x0204: flag(True),  # câble virtuel
        0x0205: flag(True),  # se reconnecte seul
        0x0206: sequence([
            sequence([element.unsigned_integer_8(0x22), element.text_string(KEYBOARD_REPORT_MAP)])
        ]),
        0x020E: flag(True),  # protocole de démarrage
    }
    return [sdp.ServiceAttribute(name, value) for name, value in attributes.items()]


class Obex:
    """Échange OBEX minimal, des deux côtés, écrit sans partager de code avec le client testé."""

    CONNECT, PUT, PUT_FINAL, DISCONNECT, CONTINUE, SUCCESS = 0x80, 0x02, 0x82, 0x81, 0x90, 0xA0

    def __init__(self, dlc):
        self.dlc = dlc
        self.buffer = b""
        self.packets: asyncio.Queue = asyncio.Queue()
        dlc.sink = self._receive

    def _receive(self, data: bytes):
        self.buffer += data
        while len(self.buffer) >= 3 and len(self.buffer) >= (length := int.from_bytes(self.buffer[1:3])):
            packet, self.buffer = self.buffer[:length], self.buffer[length:]
            self.packets.put_nowait((packet[0], packet[3:]))

    def send(self, code: int, body: bytes = b""):
        self.dlc.write(bytes([code]) + (len(body) + 3).to_bytes(2) + body)

    async def request(self, code: int, body: bytes = b"") -> int:
        self.send(code, body)
        return (await self.packets.get())[0]

    @staticmethod
    def headers(body: bytes) -> dict[int, bytes]:
        found: dict[int, bytes] = {}
        while body:
            size = {0: 0, 1: 0, 2: 2, 3: 5}[body[0] >> 6] or int.from_bytes(body[1:3])
            start = 1 if body[0] >> 6 >= 2 else 3
            found[body[0]] = found.get(body[0], b"") + body[start:size]
            body = body[size:]
        return found

    async def serve(self, files: dict[str, bytes], refuse: bool):
        """Reçoit des fichiers, avec de petits paquets."""
        name, content = "", b""
        while True:
            code, body = await self.packets.get()
            if code == self.CONNECT:
                self.send(self.SUCCESS, bytes([0x10, 0]) + (1000).to_bytes(2))
                continue
            if code in (self.PUT, self.PUT_FINAL):
                headers = self.headers(body)
                if 0x01 in headers:
                    name, content = headers[0x01].decode("utf-16-be").rstrip("\0"), b""
                    if refuse:
                        self.send(0xC3)
                        continue
                content += headers.get(0x48, b"") + headers.get(0x49, b"")
                if code == self.PUT_FINAL:
                    files[name] = content
                self.send(self.SUCCESS if code == self.PUT_FINAL else self.CONTINUE)
                continue
            self.send(self.SUCCESS)

    async def push(self, name: str, content: bytes, announced: int | None = None, size: int = 500) -> int:
        """Envoie un fichier et rend la dernière réponse. `announced` permet de mentir sur sa taille."""
        length = len(content) if announced is None else announced
        assert await self.request(self.CONNECT, bytes([0x10, 0]) + (2000).to_bytes(2)) == self.SUCCESS
        title = name.encode("utf-16-be") + b"\0\0"
        header = b"\x01" + (len(title) + 3).to_bytes(2) + title + b"\xC3" + length.to_bytes(4)
        for start in range(0, len(content), size):
            part = content[start:start + size]
            last = start + size >= len(content)
            header += (b"\x49" if last else b"\x48") + (len(part) + 3).to_bytes(2) + part
            code = await self.request(self.PUT_FINAL if last else self.PUT, header)
            header = b""
            if code != self.CONTINUE:
                return code
        return code


class Phone(Peer):
    """Téléphone qui échange des fichiers et compare les codes d'appairage."""

    NAME = "Téléphone de test"
    CLASS = 0x5A020C
    IO = PairingDelegate.DISPLAY_OUTPUT_AND_YES_NO_INPUT
    CHANNEL = 12

    def __init__(self, air: Air, refuse: bool = False):
        super().__init__(air)
        self.refuse = refuse
        self.files: dict[str, bytes] = {}

    def prepare(self):
        rfcomm.Server(self.device).listen(self._opened, self.CHANNEL)
        element = sdp.DataElement
        stack = [
            element.sequence([element.uuid(BT_L2CAP_PROTOCOL_ID)]),
            element.sequence([element.uuid(BT_RFCOMM_PROTOCOL_ID), element.unsigned_integer_8(self.CHANNEL)]),
            element.sequence([element.uuid(UUID.from_16_bits(0x0008))]),
        ]
        self.device.sdp_service_records = {0x10005: [
            sdp.ServiceAttribute(sdp.SDP_SERVICE_RECORD_HANDLE_ATTRIBUTE_ID, element.unsigned_integer_32(0x10005)),
            sdp.ServiceAttribute(
                sdp.SDP_SERVICE_CLASS_ID_LIST_ATTRIBUTE_ID, element.sequence([element.uuid(UUID.from_16_bits(0x1105))])
            ),
            sdp.ServiceAttribute(sdp.SDP_PROTOCOL_DESCRIPTOR_LIST_ATTRIBUTE_ID, element.sequence(stack)),
            sdp.ServiceAttribute(
                sdp.SDP_BROWSE_GROUP_LIST_ATTRIBUTE_ID, element.sequence([element.uuid(sdp.SDP_PUBLIC_BROWSE_ROOT)])
            ),
        ]}

    def _opened(self, dlc):
        self.task = asyncio.create_task(Obex(dlc).serve(self.files, self.refuse))

    async def push(self, name: str, content: bytes, announced: int | None = None) -> int:
        """Envoie un fichier à l'ordinateur."""
        connection = self.connections[0] if self.connections else await self.call_host()
        uuid = UUID.from_16_bits(0x1105)
        channel = await rfcomm.find_rfcomm_channel_with_uuid(connection, uuid)
        assert channel, "service d'envoi non déclaré"
        client = rfcomm.Client(connection)
        multiplexer = await client.start()
        dlc = await multiplexer.open_dlc(channel)
        result = await Obex(dlc).push(name, content, announced)
        await multiplexer.disconnect()
        return result


class Keyboard(Peer):
    """Clavier BR/EDR."""

    NAME = "Clavier de test"
    CLASS = 0x002540

    def prepare(self):
        self.hid = hid.Device(self.device)
        self.device.sdp_service_records = {0x10002: hid_record(0x10002)}

    def type(self, usage: int):
        """Enfonce puis relâche une touche, désignée par son code HID."""
        self.hid.send_data(bytes([1, 0, 0, usage, 0, 0, 0, 0, 0]))
        self.hid.send_data(bytes([1, 0, 0, 0, 0, 0, 0, 0, 0]))


class LeKeyboard(Peer):
    """Clavier LE (HOGP) avec batterie."""

    NAME = "Clavier LE de test"
    ADDRESS = "C4:11:22:33:44:55"

    def __init__(self, air: Air):
        super().__init__(air)
        self.leds: list[bytes] = []

    def config(self):
        config = super().config()
        config.classic_enabled, config.le_enabled = False, True
        config.address = hci.Address(self.ADDRESS)
        return config

    def prepare(self):
        protected = Characteristic.READABLE | Characteristic.Permissions.READ_REQUIRES_ENCRYPTION
        read = Characteristic.Properties.READ

        def report(kind, properties, value, permissions=protected):
            reference = Descriptor(GATT_REPORT_REFERENCE_DESCRIPTOR, protected, bytes([1, kind]))
            return Characteristic(GATT_REPORT_CHARACTERISTIC, properties, permissions, value, [reference])

        self.input = report(1, read | Characteristic.Properties.NOTIFY, bytes(8))
        output = report(
            2, read | Characteristic.Properties.WRITE | Characteristic.WRITE_WITHOUT_RESPONSE,
            CharacteristicValue(read=lambda _: bytes(1), write=lambda _, value: self.leds.append(bytes(value))),
            protected | Characteristic.WRITEABLE,
        )
        self.battery = Characteristic(
            GATT_BATTERY_LEVEL_CHARACTERISTIC, read | Characteristic.Properties.NOTIFY, Characteristic.READABLE,
            bytes([87]),
        )
        self.device.add_services([
            Service(GATT_HUMAN_INTERFACE_DEVICE_SERVICE, [
                Characteristic(GATT_HID_INFORMATION_CHARACTERISTIC, read, protected, bytes([0x11, 1, 0, 3])),
                Characteristic(GATT_REPORT_MAP_CHARACTERISTIC, read, protected, KEYBOARD_REPORT_MAP),
                self.input, output,
            ]),
            Service(GATT_BATTERY_SERVICE, [self.battery]),
        ])
        self.device.advertising_data = bytes(AdvertisingData([
            (AdvertisingData.FLAGS, bytes([0x06])),
            (AdvertisingData.COMPLETE_LOCAL_NAME, self.NAME.encode()),
            (AdvertisingData.INCOMPLETE_LIST_OF_16_BIT_SERVICE_CLASS_UUIDS, bytes(GATT_HUMAN_INTERFACE_DEVICE_SERVICE)),
            (AdvertisingData.APPEARANCE, (961).to_bytes(2, "little")),
        ]))

    async def announce(self):
        await self.device.start_advertising(auto_restart=True)

    async def leave(self):
        """S'éteint en raccrochant : l'émulateur ne signale pas la perte d'une liaison LE."""
        await self.device.stop_advertising()
        while self.connections:
            with contextlib.suppress(Exception):
                await self.connections[0].disconnect()
            await asyncio.sleep(0.1)
        await self.stop()

    @property
    def address(self) -> str:
        return self.device.random_address.to_string(False)

    async def type(self, usage: int):
        for value in (usage, 0):
            await self.device.notify_subscribers(self.input, bytes([0, 0, value, 0, 0, 0, 0, 0]))


class Impostor(LeKeyboard):
    """Reprend l'adresse et les services d'un clavier connu, sans sa clé, et tape dès la connexion."""

    def __init__(self, air: Air, usage: int):
        super().__init__(air)
        self.usage, self.sent = usage, 0

    async def announce(self):
        await self.device.start_advertising(auto_restart=False)

    def _connected(self, connection):
        super()._connected(connection)
        self.task = asyncio.ensure_future(self._inject(connection))

    async def _inject(self, connection):
        while connection in self.connections:
            for value in (self.usage, 0):
                report = bytes([0, 0, value, 0, 0, 0, 0, 0])
                await self.device.gatt_server.notify_subscriber(connection, self.input, report, force=True)
            self.sent += 1
            await asyncio.sleep(0.05)


def which(program: str) -> str:
    path = shutil.which(program)
    assert path, f"{program} introuvable"
    return path
