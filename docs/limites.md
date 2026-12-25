# Limites

## Ce qui a été vérifié, et comment

Les [essais de bout en bout](developpement.md#essais-de-bout-en-bout) font tourner le démon sur un vrai noyau Arch Linux, dans une machine virtuelle. Le contrôleur est émulé par `btvirt` (projet BlueZ) et les appareils par [Bumble](https://google.github.io/bumble/). PipeWire et WirePlumber sont les vrais.

| Domaine | Vérifié face à des appareils simulés |
| --- | --- |
| Appairage | Confirmation, code affiché, appairage entrant, reprise depuis BlueZ 5.88 |
| Son | Lecture A2DP, volume dans les deux sens, changement de codec, redémarrage de WirePlumber |
| Téléphonie | Canal HFP et niveau de batterie |
| Saisie | Clavier BR/EDR et LE, voyants, batterie, reconnexion, clavier imité par un autre appareil |
| Fichiers | Envoi, réception, refus, taille mensongère |
| Robustesse | Contrôleur débranché puis rebranché, extinction, mode avion, coupures, arrêt de PipeWire |
| Installation | Service systemd confiné, politique D-Bus, aller-retour avec BlueZ, commandes courantes de `bluetoothctl` |

## Ce qui n'a pas été vérifié

L'installation et l'allumage de l'adaptateur ont réussi sur une puce réelle. **Aucun essai n'a encore eu lieu avec un appareil réel.** En particulier :

- la radio : portée, interférences, coexistence avec le Wi-Fi ;
- la mise en veille et le réveil de la machine, et le réveil par un clavier ;
- la réinitialisation d'une puce USB réellement figée ;
- la voix des appels sur la liaison SCO : seule la signalisation a été éprouvée ;
- les codecs AAC, aptX et LDAC avec de vrais casques, qui s'écartent parfois de la norme ;
- les manettes, les souris et les claviers du commerce ;
- dans l'interface : le fond translucide sous Hyprland, le sélecteur de fichiers et le glisser-déposer.

Avant de désinstaller BlueZ, le garder à côté pendant quelques jours : [revenir en arrière](../README.md#revenir-à-bluez) tient en deux commandes.

## Ce qui n'est pas pris en charge

| Absent de la version 0.1 | Conséquence |
| --- | --- |
| LE Audio (BAP, LC3, Auracast) | Ces casques fonctionnent en Bluetooth classique, s'ils le proposent |
| API GATT de `org.bluez` | Pas d'accès aux capteurs et objets connectés depuis un programme tiers |
| Annonces et rôle de périphérique LE | L'ordinateur ne se présente pas comme un appareil LE |
| Partage de connexion (PAN) | Utiliser le Wi-Fi ou l'USB du téléphone |
| Bluetooth Mesh | — |
| OBEX hors « Object Push » | Pas de navigation dans les fichiers ou contacts du téléphone |
| Lecteurs MPRIS de la session | Les touches des casques agissent comme un clavier multimédia. Pour afficher le morceau sur l'appareil, lancer `mpris-proxy` (paquet bluez-utils) |
| `bluetoothctl` | Les commandes courantes répondent ; les menus `gatt`, `advertise` et `monitor` non |

## Remplacer BlueZ : le compromis

BlueZ connaît vingt ans d'exceptions propres à tel ou tel matériel. hdg-bluetooth repart de la norme et du noyau : le code est plus court, mais ces exceptions restent à découvrir. Le choix de garder l'API `org.bluez` limite ce risque : le démon, la ligne de commande et l'interface sont indépendants, et le client s'en tient à l'API de BlueZ, réinitialisation du contrôleur exceptée. Recherche, appairage et oubli en ligne de commande sont vérifiés avec le vrai `bluetoothd` ; l'agent et l'interface passent par les mêmes appels, sans essai dédié. En cas de problème avec un appareil, revenir à `bluetooth.service` ne devrait donc pas faire perdre l'interface.
