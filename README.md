<div align="center">

<img src="data/hdg-bluetooth.svg" width="96" alt="">

# hdg-bluetooth

**Le Bluetooth d'Arch Linux en un seul paquet : le service, la ligne de commande et l'interface.**

[![Version](https://img.shields.io/github/v/release/hdg-zero/hdg-bluetooth?style=flat-square&labelColor=000000&label=version&color=8297a6)](https://github.com/hdg-zero/hdg-bluetooth/releases/latest)
[![Arch Linux](https://img.shields.io/badge/Arch_Linux-x86__64-8297a6?style=flat-square&labelColor=000000&logo=archlinux&logoColor=white)](https://archlinux.org)
[![Rust](https://img.shields.io/badge/Rust-2024-8297a6?style=flat-square&labelColor=000000&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Quickshell](https://img.shields.io/badge/Quickshell-0.3.2%2B-8297a6?style=flat-square&labelColor=000000&logo=qt&logoColor=white)](https://quickshell.org)
[![CI](https://img.shields.io/github/actions/workflow/status/hdg-zero/hdg-bluetooth/ci.yml?branch=main&style=flat-square&labelColor=000000&label=CI&color=8297a6)](https://github.com/hdg-zero/hdg-bluetooth/actions/workflows/ci.yml)
[![Bout en bout](https://img.shields.io/github/actions/workflow/status/hdg-zero/hdg-bluetooth/e2e.yml?branch=main&style=flat-square&labelColor=000000&label=bout%20en%20bout&color=8297a6)](https://github.com/hdg-zero/hdg-bluetooth/actions/workflows/e2e.yml)
[![Licence MIT](https://img.shields.io/badge/licence-MIT-8297a6?style=flat-square&labelColor=000000)](LICENSE)

[Installation](#installation) · [Utilisation](#utilisation) · [Documentation interactive](https://hdg-zero.github.io/hdg-bluetooth/) · [Limites](docs/limites.md)

</div>

<p align="center">
  <img src="docs/img/liste.webp" width="270" alt="Liste des appareils, avec leur batterie">
  <img src="docs/img/appareil.webp" width="270" alt="Page d'un casque : profil audio et réglages">
  <img src="docs/img/appairage.webp" width="270" alt="Question d'appairage avec un code à comparer">
</p>

hdg-bluetooth remplace `bluetoothd` **et** l'application de gestion (Overskride, Blueman…). Son démon parle directement au noyau et présente la même API D-Bus que BlueZ : PipeWire, WirePlumber et `Quickshell.Bluetooth` fonctionnent sans modification.

> [!IMPORTANT]
> Version 0.1 : éprouvée de bout en bout avec un vrai noyau Arch, mais face à des appareils **simulés**. Elle s'installe et allume une puce réelle, mais n'a pas encore été essayée avec des appareils réels. BlueZ peut rester installé, et [revenir en arrière](#revenir-à-bluez) tient en deux commandes. Voir [ce qui a été vérifié et ce qui ne l'a pas été](docs/limites.md).

## Fonctionnalités

- **Son** : A2DP dans les deux sens, choix du codec, volume synchronisé avec le casque, touches multimédia, morceau en cours, appels (HFP/HSP) par PipeWire.
- **Claviers, souris et manettes**, classiques et LE (HOGP), avec batterie et voyants.
- **Fichiers** : envoi et réception (Object Push), avec progression et annulation.
- **Reconnexion automatique** : après une coupure, un réveil ou un redémarrage. Une déconnexion demandée est respectée.
- **Reprise des appairages de BlueZ** au premier démarrage : rien à appairer de nouveau.
- **Contrôleur figé** : détecté et réinitialisé, sans redémarrer la machine.
- **Interface au clavier comme à la souris**, dans le style « Noir mat » de [hdg-disk](https://github.com/hdg-zero/hdg-disk).
- **`hdg-bluetooth doctor`** : dit ce qui empêche le Bluetooth de fonctionner, avec la commande qui le corrige.

## Installation

Télécharger le paquet de la [dernière version](https://github.com/hdg-zero/hdg-bluetooth/releases/latest), puis :

```bash
gh attestation verify hdg-bluetooth-*.pkg.tar.zst --repo hdg-zero/hdg-bluetooth   # facultatif : prouve son origine
sudo pacman -U hdg-bluetooth-*.pkg.tar.zst
```

Ou le construire depuis les sources :

```bash
git clone https://github.com/hdg-zero/hdg-bluetooth.git
cd hdg-bluetooth/packaging && makepkg -si
```

Puis passer de BlueZ à hdg-bluetooth :

```bash
sudo systemctl disable --now bluetooth
sudo systemctl enable --now hdg-bluetooth
systemctl --user enable --now hdg-bluetooth-agent
hdg-bluetooth doctor
```

### Mettre à jour

Installer le nouveau paquet de la même façon, puis :

```bash
sudo systemctl restart hdg-bluetooth
systemctl --user restart hdg-bluetooth-agent
```

### Revenir à BlueZ

```bash
sudo systemctl disable --now hdg-bluetooth
sudo systemctl enable --now bluetooth
```

Les données de BlueZ (`/var/lib/bluetooth`) sont lues une fois et jamais modifiées. Un appareil appairé **après** le passage à hdg-bluetooth n'est connu que de lui.

## Utilisation

```bash
hdg-bluetooth                          # résumé
hdg-bluetooth ui                       # interface graphique (--toggle : ouvrir ou fermer)
hdg-bluetooth scan                     # appareils des alentours
hdg-bluetooth pair "WH-1000"           # une partie du nom suffit
hdg-bluetooth connect casque
hdg-bluetooth audio casque             # profils et codecs proposés
hdg-bluetooth send téléphone photo.jpg
hdg-bluetooth power toggle
hdg-bluetooth --json list | jq         # tout est disponible en JSON
```

L'interface se pilote entièrement au clavier :

| Touche | Action |
| --- | --- |
| <kbd>↑</kbd> <kbd>↓</kbd> <kbd>Tab</kbd> | Parcourir |
| <kbd>Espace</kbd> | Connecter ou déconnecter |
| <kbd>Entrée</kbd> | Ouvrir la page de l'appareil |
| <kbd>F5</kbd> ou <kbd>Ctrl</kbd> <kbd>R</kbd> | Chercher des appareils |
| <kbd>Échap</kbd> | Revenir, puis fermer |

Déposer des fichiers sur un appareil les lui envoie. L'intégration à Hyprland (raccourci, règle de fenêtre) est décrite dans [docs/utilisation.md](docs/utilisation.md#hyprland).

## Fonctionnement

```mermaid
flowchart LR
    subgraph session["Session de l'utilisateur"]
        ui["Interface<br/>Quickshell"]
        cli["hdg-bluetooth<br/>ligne de commande"]
        agent["Agent<br/>questions, fichiers, notifications"]
        pw["PipeWire<br/>WirePlumber"]
    end
    subgraph systeme["Système"]
        daemon["hdg-bluetoothd"]
        kernel["Noyau Linux"]
    end
    ui <-- "socket, JSON" --> agent
    cli --> agent
    cli -- "D-Bus org.bluez" --> daemon
    agent <-- "D-Bus org.bluez" --> daemon
    pw <-- "D-Bus org.bluez" --> daemon
    daemon <-- "mgmt, L2CAP, RFCOMM" --> kernel
    pw <-. "son, sans passer par le démon" .-> kernel
```

| Document | Contenu |
| --- | --- |
| [Documentation interactive](https://hdg-zero.github.io/hdg-bluetooth/) | Carte du système à explorer, scénarios pas à pas, diagnostic guidé |
| [Utilisation](docs/utilisation.md) | Commandes, réglages, Hyprland, dépannage |
| [Architecture](docs/architecture.md) | Choix techniques, démon, séquences, sécurité |
| [Protocoles](docs/protocoles.md) | API D-Bus, socket de l'agent, fichiers |
| [Limites](docs/limites.md) | Ce qui n'est pas pris en charge, ce qui n'a pas été vérifié |
| [Développement](docs/developpement.md) | Compiler, tester, publier |

## Licence

[MIT](LICENSE)
