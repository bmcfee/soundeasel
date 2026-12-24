CLAP_DIR ?= $(HOME)/.clap
PREFIX ?= $(HOME)/.local
BIN_DIR ?= $(PREFIX)/bin
APP_DIR ?= $(PREFIX)/share/applications
ICON_DIR ?= $(PREFIX)/share/icons/hicolor/scalable/apps

STANDALONE_BINS := \
	soundeasel-sc88pro \
	soundeasel-reface-cs \
	soundeasel-reface-dx

CLAP_BUNDLES := \
	soundeasel-sc88pro.clap \
	soundeasel-reface-cs.clap \
	soundeasel-reface-dx.clap

.PHONY: build-standalone bundle-clap bundle-sc88pro bundle-reface-cs bundle-reface-dx install-clap install-desktop package-deb test

build-standalone:
	cargo build --release -p sc88pro-standalone --bin soundeasel-sc88pro
	cargo build --release -p reface-cs-standalone --bin soundeasel-reface-cs
	cargo build --release -p reface-dx-standalone --bin soundeasel-reface-dx

bundle-sc88pro:
	cargo xtask bundle sc88pro-clap --release

bundle-reface-cs:
	cargo xtask bundle reface-cs-clap --release

bundle-reface-dx:
	cargo xtask bundle reface-dx-clap --release

bundle-clap: bundle-sc88pro bundle-reface-cs bundle-reface-dx

install-clap: bundle-clap
	mkdir -p "$(CLAP_DIR)"
	@for bundle in $(CLAP_BUNDLES); do \
		ln -sfn "$(CURDIR)/target/bundled/$$bundle" "$(CLAP_DIR)/$$bundle"; \
		echo "Installed CLAP plugin -> $(CLAP_DIR)/$$bundle"; \
	done

install-desktop: build-standalone
	mkdir -p "$(BIN_DIR)" "$(APP_DIR)" "$(ICON_DIR)"
	@for app in $(STANDALONE_BINS); do \
		install -m 0755 "$(CURDIR)/target/release/$$app" "$(BIN_DIR)/$$app"; \
		install -m 0644 "$(CURDIR)/packaging/linux/applications/$$app.desktop" "$(APP_DIR)/$$app.desktop"; \
		install -m 0644 "$(CURDIR)/packaging/linux/icons/$$app.svg" "$(ICON_DIR)/$$app.svg"; \
		echo "Installed desktop app -> $(BIN_DIR)/$$app + $(APP_DIR)/$$app.desktop"; \
	done
	@if command -v update-desktop-database >/dev/null 2>&1; then \
		update-desktop-database -q "$(APP_DIR)" || true; \
	fi
	@if command -v gtk-update-icon-cache >/dev/null 2>&1; then \
		gtk-update-icon-cache -q -t -f "$(PREFIX)/share/icons/hicolor" || true; \
	fi

package-deb: build-standalone bundle-clap
	./scripts/package_deb.sh --out-dir dist

test:
	RUSTFLAGS="-D warnings" cargo test --workspace --all-targets
