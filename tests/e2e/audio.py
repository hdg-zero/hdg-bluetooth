"""Session audio réelle : PipeWire et WirePlumber, sans matériel son."""

from __future__ import annotations

import asyncio
import json
import os
import subprocess
import tempfile
from pathlib import Path

from bench import OUT, until

# Sans écran de connexion, WirePlumber croirait la session inactive et ignorerait le Bluetooth.
WIREPLUMBER = """
wireplumber.profiles = { main = { monitor.bluez.seat-monitoring = disabled } }
monitor.bluez.properties = { bluez5.enable-sbc-xq = true }
"""


class AudioSession:
    def __init__(self):
        self.root = Path(tempfile.mkdtemp(prefix="audio"))
        self.processes: list[subprocess.Popen] = []
        self.environment = {
            **os.environ,
            "XDG_RUNTIME_DIR": str(self.root),
            "XDG_CONFIG_HOME": str(self.root / "config"),
            "XDG_STATE_HOME": str(self.root / "state"),
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path={self.root}/bus",
            "PIPEWIRE_DEBUG": "3",
            "WIREPLUMBER_DEBUG": "3,spa.bluez5*:4",
        }

    def _run(self, *command: str):
        log = open(OUT / f"{command[0]}.log", "a")
        self.processes.append(subprocess.Popen(command, env=self.environment, stdout=log, stderr=log))

    async def start(self) -> AudioSession:
        settings = self.root / "config/wireplumber/wireplumber.conf.d"
        settings.mkdir(parents=True)
        (settings / "test.conf").write_text(WIREPLUMBER)
        self._run("dbus-daemon", "--session", "--nofork", f"--address=unix:path={self.root}/bus")
        await until((self.root / "bus").exists, "bus de session")
        self._run("pipewire")
        await until((self.root / "pipewire-0").exists, "PipeWire")
        self._run("wireplumber")
        return self

    def restart(self, name: str):
        """Tue un programme sans ménagement et le relance."""
        for process in list(self.processes):
            if process.args[0] == name:
                process.kill()
                process.wait()
                self.processes.remove(process)
        self._run(name)

    async def output(self, *command: str) -> str:
        process = await asyncio.create_subprocess_exec(
            *command, env=self.environment, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE
        )
        out, error = await process.communicate()
        assert process.returncode == 0, f"{command} : {error.decode()}"
        return out.decode()

    async def objects(self, kind: str) -> list[dict]:
        dump = json.loads(await self.output("pw-dump") or "[]")
        return [o for o in dump if o["type"].endswith(f":{kind}")]

    async def node(self, media_class: str) -> dict | None:
        """Nœud Bluetooth d'une classe donnée, comme `Audio/Sink`."""
        for node in await self.objects("Node"):
            props = node["info"]["props"]
            if props.get("media.class") == media_class and "api.bluez5.address" in props:
                return node
        return None

    async def card(self) -> dict | None:
        for device in await self.objects("Device"):
            if device["info"]["props"].get("device.api") == "bluez5":
                return device
        return None

    async def play(self, target: int, seconds: float = 3):
        """Joue un son vers un nœud."""
        sound = self.root / "tone.raw"
        sound.write_bytes(bytes(int(48000 * 4 * seconds)))
        await self.output("pw-cat", "--playback", "--raw", "--rate=48000", "--channels=2", "--format=s16",
                          f"--target={target}", str(sound))

    def close(self):
        for process in reversed(self.processes):
            process.terminate()
        for process in self.processes:
            process.wait()
