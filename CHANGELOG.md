# Journal des modifications

Format : [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/). Versions : [SemVer](https://semver.org/lang/fr/).

## [Non publié]

### Modifié

- Icône et interface alignées sur hdg-disk : fond noir opaque, cartes à bord fin, trait d'accent sur l'élément actif, jauges de batterie. `HDG_BLUETOOTH_GLASS=1` remplace `HDG_BLUETOOTH_OPAQUE=1` : le fond translucide devient l'option.

### Corrigé

- L'interface pouvait rester sur « éteint » après un redémarrage du démon, l'agent appliquant les signaux D-Bus dans le désordre.
- Au clavier, les flèches s'arrêtaient sur les titres de la liste au lieu de passer à l'appareil suivant.

## [0.1.0]

Première version.

### Ajouté

- Démon `hdg-bluetoothd`, qui remplace `bluetoothd` derrière la même API D-Bus `org.bluez`.
- Son A2DP dans les deux sens, volume synchronisé, télécommande AVRCP, téléphonie confiée à PipeWire.
- Claviers, souris et manettes, BR/EDR et LE, avec batterie.
- Appairage par code, confirmation ou saisie, et reprise des appairages de BlueZ.
- Reconnexion automatique, et réinitialisation d'un contrôleur qui ne répond plus.
- Ligne de commande `hdg-bluetooth`, avec sortie JSON, complétions et diagnostic (`doctor`).
- Agent de session : questions d'appairage, envoi et réception de fichiers, notifications, batterie faible.
- Interface graphique Quickshell.
- Services systemd confinés, politique D-Bus et paquet Arch.
- Essais de bout en bout dans une machine virtuelle, avec contrôleur et appareils simulés.

[Non publié]: https://github.com/hdg-zero/hdg-bluetooth/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/hdg-zero/hdg-bluetooth/releases/tag/v0.1.0
