# Architecture

Trois programmes, un seul paquet. Chacun peut s'arrêter ou redémarrer sans emporter les autres.

| Programme | Rôle | Vie |
| --- | --- | --- |
| `hdg-bluetoothd` | Tient le contrôleur et présente `org.bluez` | Service système |
| `hdg-bluetooth agent` | Pose les questions, transfère les fichiers, notifie, sert l'interface | Service de session |
| `hdg-bluetooth` | Ligne de commande | À la demande |
| Interface (`ui/`) | Fenêtre Quickshell, simple vue de l'état tenu par l'agent | À la demande : rien en mémoire fenêtre fermée |

## Choix techniques

| Choix | Raison | Écarté |
| --- | --- | --- |
| Remplacer `bluetoothd`, pas le noyau | Pilotes, HCI, L2CAP, RFCOMM et chiffrement sont dans Linux, avec une interface stable (`mgmt`) | Pile complète en espace utilisateur : perd l'intégration des pilotes et des micrologiciels |
| Garder l'API D-Bus `org.bluez` | PipeWire, WirePlumber et les barres de bureau marchent sans changement ; retour arrière immédiat | API nouvelle : il faudrait réécrire le greffon audio de PipeWire |
| Rust | Le démon a des privilèges et lit des trames venues de la radio : la sûreté mémoire compte | C, C++ |
| tokio sur un seul thread | Le démon attend presque tout le temps ; aucun verrou, aucun accès concurrent | Un thread par appareil |
| Quickshell pour l'interface | Déjà présent dans le shell visé, même style, rendu Wayland natif | GTK 4 + libadwaita : seconde charte graphique |
| JSON pour les données | Lisible, versionnable, réparable à la main | Base SQLite : inutile pour quelques dizaines d'appareils |

## Vue d'ensemble

```mermaid
flowchart TB
    subgraph user["Session"]
        ui["Interface QML"] <-->|"socket Unix, JSON"| agent["Agent"]
        cli["Ligne de commande"] -->|"envoi de fichiers, profil audio"| agent
        wp["WirePlumber / PipeWire"]
        notif["Serveur de notifications"]
        agent --> notif
    end
    subgraph root["hdg-bluetoothd"]
        bus["bus · arbre d'objets org.bluez"]
        core["daemon · adapter · device"]
        audio["a2dp · avrcp · media"]
        input["hid · gatt"]
        serial["profiles · sdp"]
        auto["policy · pairing · store"]
        sys["sys · seul module unsafe"]
        bus --- core
        core --- audio & input & serial & auto
        audio & input & serial --- sys
    end
    subgraph linux["Noyau"]
        mgmt["mgmt"]
        l2["L2CAP / RFCOMM / SCO"]
        hidp["hidp · uhid · uinput"]
        usb["btusb, btintel…"]
        mgmt & l2 --- usb
    end
    agent & cli & wp <-->|"D-Bus système"| bus
    sys <--> mgmt & l2 & hidp
    wp <-.->|"son : socket transmise par le démon"| l2
```

Le son ne traverse jamais le démon : il négocie le flux, ouvre le canal, puis donne la socket à PipeWire. Un arrêt du démon ne peut donc pas provoquer de craquement, et sa charge reste nulle pendant l'écoute.

Au repos, sans appareil, le démon occupe 5,1 Mio de mémoire résidente, contre 6,4 pour `bluetoothd` 5.88 dans la même machine virtuelle.

## Les trois paquets Rust

- **`crates/proto`** : codecs purs (mgmt, SDP, AVDTP, AVCTP/AVRCP, ATT, OBEX, EIR). Ni entrée-sortie, ni `unsafe`. Chaque lecture est bornée ; des tests de propriétés y envoient des octets quelconques.
- **`crates/daemon`** : le service. Tout le code `unsafe` tient dans `sys/`, le reste ne voit que des types sûrs.
- **`crates/client`** : ligne de commande, agent et lanceur de l'interface.

## Séquences

### Appairage et première connexion

```mermaid
sequenceDiagram
    actor U as Utilisateur
    participant I as Interface
    participant A as Agent
    participant D as hdg-bluetoothd
    participant N as Noyau
    participant C as Casque
    U->>I: Appairer
    I->>A: {"method":"pair"}
    A->>D: Device1.Pair
    D->>N: Pair Device
    N->>C: liaison, échange de clés
    N-->>D: User Confirmation Request
    D->>A: Agent1.RequestConfirmation 482915
    A-->>I: question
    U->>I: Les codes sont identiques
    I->>A: {"method":"answer"}
    A-->>D: accepté
    D->>N: User Confirmation Reply
    N-->>D: New Link Key
    D->>D: clé enregistrée, appareil de confiance
    A->>D: Device1.Connect
    D->>C: SDP : quels services ?
    D->>C: ouverture du son, de la télécommande, de la téléphonie
    D-->>A: Connected
```

### Lecture audio

```mermaid
sequenceDiagram
    participant W as WirePlumber
    participant D as hdg-bluetoothd
    participant C as Casque
    W->>D: Media1.RegisterApplication (codecs)
    D->>C: AVDTP Discover, Get Capabilities
    D->>W: MediaEndpoint1.SelectConfiguration
    W-->>D: codec et réglages
    D->>C: Set Configuration, Open
    D-->>W: objet MediaTransport1
    Note over W,C: un lecteur démarre
    W->>D: MediaTransport1.Acquire
    D->>C: Start
    D-->>W: socket L2CAP
    W->>C: son encodé, sans intermédiaire
```

### Appareil perdu puis retrouvé

```mermaid
stateDiagram-v2
    [*] --> Connecté
    Connecté --> Attente: coupure subie
    Connecté --> Déconnecté: déconnexion demandée, appareil éteint
    Attente --> Rappel: 1, 2, 4… 64 s
    Rappel --> Connecté: réponse
    Rappel --> Attente: échec
    Attente --> Déconnecté: 7 essais
    Attente --> Connecté: l'appareil revient seul
    Déconnecté --> Connecté: demande, ou retour de l'appareil
```

Les appareils LE suivent un autre chemin : le noyau les guette et les reconnecte, sans minuterie dans le démon.

## Robustesse

| Panne | Réponse |
| --- | --- |
| Contrôleur muet (12 s sans réponse à une commande) | Réinitialisation USB ou du pilote, trois fois au plus en dix minutes |
| Contrôleur présent mais jamais annoncé par le noyau | Même réinitialisation, après contrôle de `/sys/class/bluetooth` |
| Démon bloqué | Chien de garde systemd : redémarrage après 30 s |
| Démon arrêté sur une erreur | Redémarrage après 1 s ; appareils et clés relus, appareils rappelés |
| WirePlumber redémarre | Il s'enregistre de nouveau, le démon rouvre le son des appareils connectés |
| Coupure de courant pendant une écriture | Fichier temporaire puis renommage : l'ancienne version ou la nouvelle, jamais un fichier tronqué |
| Fichier d'appareil illisible | Écarté et signalé, les autres appareils restent |
| Programme client qui disparaît | Ses recherches, agents, profils et codecs sont retirés |
| Appareil qui répond n'importe quoi, ou sans fin | Lectures et tailles bornées, délai sur chaque échange et sur l'ensemble |
| Mode avion quitté | L'adaptateur que l'utilisateur avait laissé allumé se rallume |
| Service arrêté pendant une réinitialisation | Le contrôleur est rendu au système avant la sortie |

## Sécurité

- **Service confiné** : trois capacités (`NET_ADMIN`, `NET_RAW`, `NET_BIND_SERVICE`), système en lecture seule, aucun accès au réseau IP ni aux dossiers personnels, appels système filtrés. Un essai de bout en bout vérifie que le service fonctionne ainsi, et que `systemd-analyze security` reste sous 3.
- **Invisible par défaut** : l'ordinateur n'est ni visible ni joignable par un inconnu. La visibilité s'éteint d'elle-même.
- **Usurpation** : une adresse Bluetooth s'imite, une clé non. Avec un appareil LE appairé, rien n'est échangé avant que le noyau confirme le chiffrement de la liaison (voir ci-dessous). Chaque transport, BR/EDR ou LE, demande sa propre clé, et une annonce radio ne change rien à ce que le démon sait d'une adresse appairée.
- **Accès** : un appareil non appairé n'ouvre aucun service. Un appareil appairé sans être de confiance demande une autorisation à chaque service, et chaque fichier reçu doit être accepté.
- **Clés** : `/var/lib/hdg-bluetooth`, lisible par root seulement. Elles n'apparaissent jamais dans le journal.
- **Fichiers reçus** : le nom proposé est réduit à son dernier élément, jamais d'écrasement, jamais d'ouverture automatique. L'envoi s'arrête s'il dépasse la taille acceptée par l'utilisateur.
- **Noms reçus** : sans caractère de contrôle ni inversion du sens de lecture, qui cacherait la véritable extension d'un fichier.

### Reconnexion d'un clavier LE

Le périphérique d'entrée survit aux coupures pour ne pas perdre la première touche. Il ne doit donc écouter que le vrai clavier.

```mermaid
sequenceDiagram
    participant K as Appareil
    participant N as Noyau
    participant D as hdg-bluetoothd
    participant E as Périphérique d'entrée
    K->>N: annonce, avec l'adresse du clavier
    N->>D: liaison ouverte, en clair
    K--xD: touche en clair : ignorée
    D->>N: chiffrer avec la clé d'appairage
    alt L'appareil a la clé
        N-->>D: liaison chiffrée
        K->>D: touche
        D->>E: rapport de saisie
    else L'appareil n'a pas la clé
        N--xK: liaison coupée
    end
```
