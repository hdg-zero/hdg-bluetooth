# syntax=docker/dockerfile:1
# Racine Arch Linux de la machine virtuelle de test. Construite par prepare-rootfs.sh, jamais exécutée comme conteneur.
ARG BASE=archlinux:base-devel

# btvirt, l'émulateur de contrôleurs de BlueZ, n'est dans aucun paquet.
FROM ${BASE} AS btvirt
ARG BLUEZ=5.88
ARG BLUEZ_SHA256=6952c39eb5f8b0ee712cc50ab3bcff03be17c410dd97ca640f4849d9a1653ba3
RUN pacman -Syu --noconfirm --needed dbus glib2 python
RUN curl -fsSL "https://www.kernel.org/pub/linux/bluetooth/bluez-$BLUEZ.tar.xz" -o /tmp/bluez.tar.xz \
    && echo "$BLUEZ_SHA256  /tmp/bluez.tar.xz" | sha256sum -c - \
    && mkdir /tmp/bluez && tar xf /tmp/bluez.tar.xz -C /tmp/bluez --strip-components=1 \
    && cd /tmp/bluez \
    && ./configure --enable-testing --disable-systemd --disable-cups --disable-obex --disable-manpages \
        --disable-udev --disable-client --disable-mesh \
    && make -j"$(nproc)" emulator/btvirt

FROM ${BASE}
RUN pacman -Syu --noconfirm --needed \
        bluez bluez-utils busybox dbus kmod linux pipewire pipewire-audio python python-pip wireplumber \
    && rm -rf /var/cache/pacman/pkg/* /usr/lib/firmware /usr/share/{doc,man,info}
COPY requirements.txt /tmp/requirements.txt
RUN python -m venv /opt/bench && /opt/bench/bin/pip install --no-cache-dir -r /tmp/requirements.txt
COPY --from=btvirt /tmp/bluez/emulator/btvirt /usr/local/bin/btvirt
