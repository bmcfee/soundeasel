CLAP_DIR ?= $(HOME)/.clap
CLAP_BUNDLE := target/bundled/soundeasel-sc88pro.clap

.PHONY: bundle-clap install-clap test

bundle-clap:
	cargo xtask bundle sc88pro-clap --release

install-clap: bundle-clap
	mkdir -p "$(CLAP_DIR)"
	ln -sfn "$(CURDIR)/$(CLAP_BUNDLE)" "$(CLAP_DIR)/soundeasel-sc88pro.clap"
	@echo "Installed CLAP plugin -> $(CLAP_DIR)/soundeasel-sc88pro.clap"

test:
	RUSTFLAGS="-D warnings" cargo test --workspace --all-targets
