# Utilisation

## Commandes

Un appareil se désigne par son adresse, son nom, ou une partie de son nom. `--json` donne une sortie exploitable par un script, pour toutes les commandes.

| Commande | Effet |
| --- | --- |
| `hdg-bluetooth` | Adaptateur et appareils connectés |
| `list`, `show APPAREIL` | Appareils connus, détails |
| `scan [-s SECONDES]` | Appareils des alentours |
| `pair APPAREIL` | Appaire, puis connecte |
| `connect`, `disconnect` | Connecte, déconnecte |
| `trust`, `untrust` | L'appareil utilise les services sans demander, ou non |
| `block`, `unblock` | Refuse tout de l'appareil, ou lève le blocage |
| `rename APPAREIL NOM` | Renomme ; un nom vide rend le nom d'origine |
| `forget APPAREIL` | Efface l'appareil et ses clés |
| `power on\|off\|toggle` | Allume ou éteint ; le choix est retenu au redémarrage |
| `discoverable on\|off\|toggle` | Rend l'ordinateur visible |
| `audio APPAREIL [PROFIL]` | Montre ou choisit le profil audio et le codec |
| `send APPAREIL FICHIERS…` | Envoie des fichiers |
| `ui [--toggle]` | Ouvre l'interface |
| `doctor` | Cherche ce qui empêche le Bluetooth de fonctionner |
| `reset` | Réinitialise un contrôleur qui ne répond plus |

Les complétions bash, zsh et fish sont installées par le paquet.

## Appairer

1. Mettre l'appareil en mode appairage.
2. Ouvrir l'interface (la recherche se lance avec <kbd>F5</kbd>) ou lancer `hdg-bluetooth scan`.
3. Choisir l'appareil. Si un code s'affiche, vérifier qu'il est le même des deux côtés.

Un appareil appairé depuis l'ordinateur devient « de confiance » : il se reconnecte seul. Quand c'est l'appareil qui demande l'appairage, l'agent pose la question dans une notification, ou dans l'interface si elle est ouverte.

## Reconnexions

| Situation | Comportement |
| --- | --- |
| Coupure, appareil hors de portée | Rappel après 1, 2, 4… 64 secondes, soit deux minutes en tout |
| Démarrage, réveil, Bluetooth rallumé | Les appareils connectés avant l'arrêt sont rappelés |
| Clavier, souris ou appareil LE | Connecté dès qu'il se manifeste, sans limite de temps |
| Mode avion | Le Bluetooth se coupe, puis se rallume à la sortie s'il l'était. L'allumer dans l'interface quitte le mode avion |
| Appareil éteint, ou déconnexion demandée d'un côté ou de l'autre | Pas de rappel ; l'appareil peut revenir de lui-même |

## Réglages

Le démon n'a pas de fichier de configuration : ses options se passent par systemd.

```bash
sudo systemctl edit hdg-bluetooth
```

```ini
[Service]
ExecStart=
ExecStart=/usr/lib/hdg-bluetooth/hdg-bluetoothd --no-auto-power
```

| Option | Effet |
| --- | --- |
| `--no-auto-power` | Laisse les adaptateurs éteints au démarrage |
| `--no-reconnect` | Ne rappelle pas les appareils perdus |
| `--no-recover` | Ne réinitialise pas un contrôleur figé |
| `--no-import` | Ne reprend rien de BlueZ |

Les fichiers reçus vont dans le dossier de téléchargement de la session (`XDG_DOWNLOAD_DIR`).

## Hyprland

L'agent est un service de session : il démarre avec `graphical-session.target`, donc avec UWSM. Il remplace `blueman-applet`, à retirer du démarrage automatique.

Pour [hdg-hyprland](https://github.com/hdg-zero/hdg-hyprland), en Lua :

```lua
hl.bind(MAIN_MOD .. " + B", hl.dsp.exec_cmd("hdg-bluetooth ui --toggle"), { description = "Bluetooth" })

hl.window_rule({
    name = "hdg-bluetooth",
    match = { class = "^hdg-bluetooth$" },
    float = true,
    center = true,
})
```

La fenêtre est noire et opaque, comme celle de hdg-disk. `HDG_BLUETOOTH_GLASS=1` rend son fond translucide ; ajouter alors `no_blur = false` à la règle et la placer après `no-blur-windows`.

Une barre qui utilise `Quickshell.Bluetooth` continue de fonctionner : elle parle à `org.bluez`, que le démon présente.

## Dépannage

Commencer par `hdg-bluetooth doctor` : chaque problème trouvé est suivi de la commande qui le corrige. La [documentation interactive](https://hdg-zero.github.io/hdg-bluetooth/#diagnostic) guide pas à pas.

| Symptôme | À faire |
| --- | --- |
| « le nom org.bluez est indisponible » | BlueZ tourne encore : `sudo systemctl disable --now bluetooth` |
| Aucun contrôleur | `rfkill list`, puis `sudo dmesg \| grep -i blue` (micrologiciel manquant) |
| Plus de réponse après une veille | `hdg-bluetooth reset` ; le démon le fait de lui-même quand il détecte la panne |
| Appareil connecté, mais pas de son | `systemctl --user restart wireplumber pipewire`, puis `hdg-bluetooth audio APPAREIL` |
| Son de mauvaise qualité avec le micro | Le profil d'appel est actif : choisir un profil haute fidélité avec `hdg-bluetooth audio` |
| L'appareil refuse la connexion | Il a oublié l'appairage : `hdg-bluetooth forget`, puis `pair` |

Journal détaillé :

```bash
sudo systemctl edit hdg-bluetooth       # [Service] puis Environment=RUST_LOG=debug
sudo systemctl restart hdg-bluetooth
journalctl -fu hdg-bluetooth
sudo btmon                              # échanges avec la puce (paquet bluez-utils)
```

Les clés d'appairage n'apparaissent jamais dans le journal. Les adresses des appareils, si : les masquer avant de publier un extrait.
