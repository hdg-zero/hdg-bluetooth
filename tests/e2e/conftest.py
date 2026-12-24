import asyncio
import inspect
import sys
from pathlib import Path

import pytest

import bench

sys.path.append(str(Path(__file__).parent.parent / "ui"))


@pytest.fixture(scope="session")
def loop():
    loop = asyncio.new_event_loop()
    asyncio.set_event_loop(loop)
    yield loop
    # Les appareils simulés laissent des tâches en attente : les arrêter ici évite des alertes sans intérêt.
    pending = asyncio.all_tasks(loop)
    for task in pending:
        task.cancel()
    loop.run_until_complete(asyncio.gather(*pending, return_exceptions=True))
    loop.close()


@pytest.hookimpl(tryfirst=True)
def pytest_pyfunc_call(pyfuncitem):
    """Exécute les tests asynchrones dans la boucle commune."""
    if inspect.iscoroutinefunction(pyfuncitem.obj):
        names = pyfuncitem._fixtureinfo.argnames
        arguments = {name: pyfuncitem.funcargs[name] for name in names}
        loop = pyfuncitem.funcargs["loop"]
        loop.run_until_complete(asyncio.wait_for(pyfuncitem.obj(**arguments), 300))
        return True
    return None


@pytest.fixture(autouse=True)
def mark(request, loop):
    """Sépare les tests dans le journal du démon."""
    with open(bench.OUT / "daemon.log", "a") as log:
        log.write(f"\n===== {request.node.name} =====\n")


@pytest.fixture
def air():
    air = bench.Air()
    yield air
    air.close()


@pytest.fixture
def daemon(air, loop):
    """Démon prêt à l'emploi, et vérification qu'il s'arrête proprement."""
    daemon = bench.Daemon()
    yield daemon
    if daemon.process:
        assert loop.run_until_complete(daemon.stop()) == 0, "le démon s'est arrêté sur une erreur"


@pytest.fixture
def client(daemon, loop):
    client = loop.run_until_complete(daemon.start())
    yield client
    client.bus.disconnect()


@pytest.fixture
def peers(air, loop):
    """Fabrique d'appareils simulés, éteints en fin de test."""
    started = []

    async def start(kind, *args, **options):
        peer = kind(air, *args, **options)
        started.append(peer)
        return await peer.start()

    yield start
    for peer in started:
        loop.run_until_complete(peer.stop())
