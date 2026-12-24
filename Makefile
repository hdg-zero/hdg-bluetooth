# Construction et installation. Le paquet Arch et les tests passent par ces mêmes cibles.
PREFIX ?= /usr
DESTDIR ?=
PROFILE ?= release
BIN = target/$(if $(filter release,$(PROFILE)),release,debug)

ROOT = $(DESTDIR)$(PREFIX)

.PHONY: all check e2e install uninstall

all:
	cargo build --locked --workspace $(if $(filter release,$(PROFILE)),--release)

check:
	cargo fmt --all --check
	cargo clippy --locked --workspace --all-targets -- -D warnings
	cargo test --locked --workspace

# Demande ROOTFS, préparée par tests/e2e/vm/prepare-rootfs.sh.
e2e:
	cargo build --locked --workspace
	tests/e2e/run.sh

install:
	install -Dm755 $(BIN)/hdg-bluetoothd $(ROOT)/lib/hdg-bluetooth/hdg-bluetoothd
	install -Dm755 $(BIN)/hdg-bluetooth $(ROOT)/bin/hdg-bluetooth
	install -Dm644 data/hdg-bluetooth.service $(ROOT)/lib/systemd/system/hdg-bluetooth.service
	install -Dm644 data/hdg-bluetooth-agent.service $(ROOT)/lib/systemd/user/hdg-bluetooth-agent.service
	install -Dm644 data/hdg-bluetooth.conf $(ROOT)/share/dbus-1/system.d/hdg-bluetooth.conf
	install -Dm644 data/hdg-bluetooth.desktop $(ROOT)/share/applications/hdg-bluetooth.desktop
	install -Dm644 data/hdg-bluetooth.svg $(ROOT)/share/icons/hicolor/scalable/apps/hdg-bluetooth.svg
	install -d $(ROOT)/share/hdg-bluetooth
	cp -r --no-preserve=ownership ui $(ROOT)/share/hdg-bluetooth/
	install -d $(ROOT)/share/bash-completion/completions $(ROOT)/share/zsh/site-functions $(ROOT)/share/fish/vendor_completions.d
	$(BIN)/hdg-bluetooth completions bash >$(ROOT)/share/bash-completion/completions/hdg-bluetooth
	$(BIN)/hdg-bluetooth completions zsh >$(ROOT)/share/zsh/site-functions/_hdg-bluetooth
	$(BIN)/hdg-bluetooth completions fish >$(ROOT)/share/fish/vendor_completions.d/hdg-bluetooth.fish

uninstall:
	rm -rf $(ROOT)/lib/hdg-bluetooth $(ROOT)/share/hdg-bluetooth
	rm -f $(ROOT)/bin/hdg-bluetooth \
		$(ROOT)/lib/systemd/system/hdg-bluetooth.service \
		$(ROOT)/lib/systemd/user/hdg-bluetooth-agent.service \
		$(ROOT)/share/dbus-1/system.d/hdg-bluetooth.conf \
		$(ROOT)/share/applications/hdg-bluetooth.desktop \
		$(ROOT)/share/icons/hicolor/scalable/apps/hdg-bluetooth.svg \
		$(ROOT)/share/bash-completion/completions/hdg-bluetooth \
		$(ROOT)/share/zsh/site-functions/_hdg-bluetooth \
		$(ROOT)/share/fish/vendor_completions.d/hdg-bluetooth.fish
