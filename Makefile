CLAP_DIR ?= $(HOME)/.clap
CLAP_BUNDLES := \
	soundeasel-sc88pro.clap \
	soundeasel-reface-cs.clap \
	soundeasel-reface-dx.clap

.PHONY: bundle-clap bundle-sc88pro bundle-reface-cs bundle-reface-dx install-clap test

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

test:
	RUSTFLAGS="-D warnings" cargo test --workspace --all-targets
