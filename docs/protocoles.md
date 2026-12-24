# Protocoles

## D-Bus : `org.bluez`

Mêmes objets, mêmes signatures et mêmes noms d'erreurs que [BlueZ](https://git.kernel.org/pub/scm/bluetooth/bluez.git/tree/doc).

| Objet | Interfaces |
| --- | --- |
| `/org/bluez` | `AgentManager1`, `ProfileManager1`, `io.github.hdg_zero.Bluetooth1` |
| `/org/bluez/hciN` | `Adapter1`, `Media1`, `BatteryProviderManager1` |
| `…/dev_XX_XX_XX_XX_XX_XX` | `Device1`, `Battery1`, `Input1` |
| `…/dev_…/sepN` | `MediaEndpoint1` |
| `…/dev_…/fdN` | `MediaTransport1` |

Interfaces appelées par le démon chez les programmes inscrits : `Agent1`, `Profile1`, `MediaEndpoint1`, `BatteryProvider1`, `org.mpris.MediaPlayer2.Player`.

### Extension

`io.github.hdg_zero.Bluetooth1`, sur `/org/bluez`. Sa présence distingue hdg-bluetoothd de BlueZ.

| Membre | Rôle |
| --- | --- |
| `Version` (propriété, `s`) | Version du démon |
| `Reset()` | Réinitialise les contrôleurs |

```bash
busctl get-property org.bluez /org/bluez io.github.hdg_zero.Bluetooth1 Version
```

## Socket de l'agent

`$XDG_RUNTIME_DIR/hdg-bluetooth.sock` : un message JSON par ligne, dans les deux sens. C'est par elle que passe toute l'interface ; une barre ou un script peut s'en servir de la même façon.

```bash
echo '{"id":1,"method":"subscribe"}' | socat -t 3600 - UNIX-CONNECT:$XDG_RUNTIME_DIR/hdg-bluetooth.sock | jq --unbuffered .
```

### Demandes

`{"id": 7, "method": "connect", "params": {"device": "/org/bluez/hci0/dev_…"}}`

| Méthode | Paramètres |
| --- | --- |
| `subscribe` | — |
| `power`, `discoverable`, `scan` | `on` |
| `connect`, `disconnect`, `pair`, `cancel-pairing`, `forget` | `device` |
| `trust`, `block` | `device`, `on` |
| `rename` | `device`, `name` |
| `audio-profile` | `device`, `profile` |
| `send` | `device`, `files` |
| `cancel-transfer`, `open-transfer` | `transfer` |
| `clear-transfers`, `reset` | — |
| `answer` | `prompt`, `accept`, `value`, `always` |

`device` est le champ `path` d'un appareil de l'état.

### Réponses

- `{"type": "result", "id": 7, "error": null}` : une par demande. `error` est un texte à montrer tel quel.
- `{"type": "state", "state": {…}}` : après `subscribe`, l'état complet, puis de nouveau à chaque changement. L'état entier plutôt que des différences : un client ne peut pas se désynchroniser.

```jsonc
{
  "running": true,            // le démon répond
  "version": "0.1.0",         // null si BlueZ tient sa place
  "adapter": { "path": "…", "address": "…", "name": "…", "powered": true, "discoverable": false, "discovering": false },
  "devices": [ /* mêmes objets que « hdg-bluetooth --json list » */ ],
  "transfers": [ { "id": 1, "incoming": true, "name": "…", "file": "photo.jpg", "size": 1024, "done": 512, "status": "active" } ],
  "prompt": { "id": 3, "kind": "confirm", "name": "…", "code": "482915" }
}
```

| `prompt.kind` | Question |
| --- | --- |
| `confirm` | Le code est-il le même des deux côtés ? |
| `pairing` | Accepter l'appairage ? |
| `service` | Laisser l'appareil utiliser ce service ? |
| `file` | Recevoir ce fichier ? |
| `pin`, `passkey` | Code à saisir, dans `value` |
| `show` | Code à taper sur l'appareil ; pas de réponse attendue |

## Fichiers

```text
/var/lib/hdg-bluetooth/
└── AA:BB:CC:DD:EE:FF/            un dossier par adaptateur
    ├── adapter.json              nom, allumé ou non, durée de visibilité
    └── devices/
        └── 11:22:33:44:55:66.json    nom, services, clés, confiance, services LE en cache
```

Dossiers en `0700`, fichiers en `0600`. Au premier démarrage avec un adaptateur, les appairages de `/var/lib/bluetooth` sont copiés ; ce dossier n'est jamais modifié.
