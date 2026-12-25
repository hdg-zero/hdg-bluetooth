# Journal des modifications

Format : [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/). Versions : [SemVer](https://semver.org/lang/fr/).

## [Non publié]

## [0.1.1] - 2026-12-24

Relecture complète du code : sécurité, justesse, robustesse et consommation. Mise à jour conseillée à ceux qui utilisent un clavier ou une souris LE.

### Sécurité

- Un appareil LE qui reprenait l'adresse d'un clavier appairé pouvait taper à sa place, car les rapports de saisie étaient acceptés avant le chiffrement de la liaison. Le démon exige maintenant ce chiffrement avant tout échange avec un appareil appairé, et ignore ce qui arrive en clair.
- Un appareil appairé en BR/EDR ne vaut plus appairage en LE, ni l'inverse : chaque transport demande sa propre clé.
- Une annonce radio ne peut plus changer la nature de l'adresse d'un appareil appairé.
- Les noms d'appareils et de fichiers perdent les caractères qui inversent le sens de lecture : un fichier ne peut plus cacher ainsi sa véritable extension.
- La réception d'un fichier s'arrête dès que l'appareil dépasse la taille qu'il a annoncée.

### Corrigé

- Mode avion : le quitter rallume le Bluetooth, et le démon ne le quitte plus de lui-même au démarrage.
- Téléphonie et fichiers : après la réinitialisation du contrôleur, leur canal pouvait passer pour ouvert et ne plus jamais l'être.
- `reset` échouait si un contrôleur avait été débranché, et s'arrêtait à la première puce qui refusait.
- Arrêter le service pendant une réinitialisation laissait la puce hors service jusqu'au prochain démarrage.
- Une commande abandonnée pouvait fausser la réponse de la suivante.
- Une question d'appairage restée une minute sans réponse disparaît de l'écran.
- Deux envois simultanés vers le même appareil perdaient le premier.
- Un fichier reçu mais impossible à enregistrer était annoncé comme reçu.
- Clavier BR/EDR qui n'est pas « de confiance » : il se connecte aussi quand la réponse à la question tarde.
- Un appareil qui répond sans fin à la lecture de ses services ne bloque plus sa connexion.
- Interface : les boutons redeviennent utilisables si l'agent s'arrête pendant une action.
- `systemctl enable --now` rendait la main trop tôt : `doctor`, lancé aussitôt, annonçait à tort un adaptateur éteint et un agent arrêté. Le service et l'agent attendent maintenant d'être prêts.

### Modifié

- Le démon ne se réveille plus à chaque paquet échangé par PipeWire ou par l'agent sur les canaux qu'il leur a remis.
- Moins de copies par événement du noyau, par annonce reçue et par touche frappée.

## [0.1.0] - 2026-12-24

Première version.

### Ajouté

- Démon `hdg-bluetoothd`, qui remplace `bluetoothd` derrière la même API D-Bus `org.bluez`.
- Son A2DP dans les deux sens, volume synchronisé, télécommande AVRCP, téléphonie confiée à PipeWire.
- Claviers, souris et manettes, BR/EDR et LE, avec batterie.
- Appairage par code, confirmation ou saisie, et reprise des appairages de BlueZ.
- Reconnexion automatique, et réinitialisation d'un contrôleur qui ne répond plus.
- Ligne de commande `hdg-bluetooth`, avec sortie JSON, complétions et diagnostic (`doctor`).
- Agent de session : questions d'appairage, envoi et réception de fichiers, notifications, batterie faible.
- Interface graphique Quickshell, dans le style de hdg-disk.
- Services systemd confinés, politique D-Bus et paquet Arch.
- Essais de bout en bout dans une machine virtuelle, avec contrôleur et appareils simulés.

[Non publié]: https://github.com/hdg-zero/hdg-bluetooth/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/hdg-zero/hdg-bluetooth/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/hdg-zero/hdg-bluetooth/releases/tag/v0.1.0
