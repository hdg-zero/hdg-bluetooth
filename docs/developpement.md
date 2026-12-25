# Développement

## Compiler

```bash
make PROFILE=debug          # ou « make » pour la version optimisée
make check                  # format, clippy, tests unitaires
scripts/qmllint.sh          # interface, sur Arch
```

| Dossier | Contenu |
| --- | --- |
| `crates/` | Protocoles, démon, client |
| `ui/` | Interface Quickshell |
| `data/` | Services systemd, politique D-Bus, menu, icône |
| `packaging/` | Paquet Arch |
| `tests/e2e/` | Essais dans une machine virtuelle |
| `tests/ui/` | Agent de démonstration et captures |

## Interface

L'interface se travaille sans Bluetooth, face à un agent de démonstration :

```bash
export XDG_RUNTIME_DIR=$(mktemp -d)                    # dans un autre terminal que la session
python tests/ui/demo_agent.py confirm                  # base, scan, off, stopped, empty, confirm, show, pin, file, transfer, busy
quickshell --path ui
```

`tests/ui/capture.sh DOSSIER SCÈNE…` photographie les scènes dans un compositeur sans écran. Un essai de bout en bout vérifie que le vrai agent produit un état de même forme que celui de démonstration.

## Essais de bout en bout

```mermaid
flowchart LR
    subgraph vm["Machine virtuelle QEMU, noyau Arch"]
        pytest --> daemon["hdg-bluetoothd"]
        pytest --> peers["Appareils Bumble<br/>casque, clavier, téléphone"]
        pw["PipeWire, WirePlumber"] <--> daemon
        daemon <--> hci0
        hci0 <--> btvirt["btvirt<br/>radio émulée"]
        peers <--> btvirt
    end
```

```bash
tests/e2e/vm/prepare-rootfs.sh build target/rootfs.tar.zst          # une fois, avec docker ou podman
sudo tests/e2e/vm/prepare-rootfs.sh unpack target/rootfs.tar.zst /opt/hdg-rootfs
sudo ROOTFS=/opt/hdg-rootfs make e2e                                # tout, une machine par fichier
sudo ROOTFS=/opt/hdg-rootfs tests/e2e/run.sh test_audio.py -k volume
```

QEMU utilise KVM s'il est disponible ; sans lui, compter quelques minutes de plus. La racine est montée en lecture seule : un essai ne laisse rien derrière lui. Les journaux sont dans `target/e2e/`.

## Intégration continue

Le dépôt est public : les machines standard de GitHub sont gratuites. Les flux restent économes pour répondre vite.

| Flux | Déclenché par | Contenu |
| --- | --- | --- |
| `ci.yml` | Code | Format, clippy, tests unitaires, ShellCheck, qmllint |
| `e2e.yml` | Démon, client, services, essais | Machine virtuelle |
| `pages.yml` | `docs/` sur `main` | Documentation interactive |
| `release.yml` | Étiquette `v*` | Paquet Arch, attestation de provenance, publication |

Un nouvel envoi annule le contrôle précédent de la même branche. Les dépendances Rust et la racine Arch sont en cache ; seules les exécutions sur `main` écrivent le cache Rust, pour rester sous la limite de 10 Go. Les actions sont épinglées par empreinte, et Dependabot les met à jour une fois par mois.

## Publier une version

1. Mettre à jour `version` dans `Cargo.toml`, `pkgver` dans `packaging/PKGBUILD` et `CHANGELOG.md`.
2. `cargo check` pour actualiser `Cargo.lock`, puis valider.
3. Une fois `main` à jour et ses contrôles au vert : `git tag vX.Y.Z && git push origin vX.Y.Z`.

Le flux refuse une étiquette qui ne correspond pas aux deux versions.

## Conventions

- Commits en anglais, [Conventional Commits](https://www.conventionalcommits.org/fr/). Documentation, commentaires et messages en français.
- `unsafe` seulement dans `crates/daemon/src/sys`, avec sa justification.
- Un défaut corrigé s'accompagne de l'essai qui le révèle.
- Rien de ce qui vient de la radio n'est cru sur parole : une adresse, un nom, une taille ou un type d'appareil peuvent mentir. Seule une liaison chiffrée avec la clé d'appairage identifie un appareil.
