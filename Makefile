# zipix — common tasks. Run `make` or `make help` to list them.

APP        := target/release/zipix.app
INSTALL_TO := /Applications

.DEFAULT_GOAL := help
.PHONY: help run dev build release test lint fmt fmt-check check icon screenshots bundle open install update uninstall clean

help: ## Show this help
	@awk 'BEGIN {FS = ":.*## "; printf "Usage: make <target>\n\n"} \
		/^[a-zA-Z_-]+:.*## / {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

run: ## Run the optimized app (pass photos with ARGS="a.jpg dir/")
	cargo run --release -- $(ARGS)

dev: ## Run a debug build (fast to compile)
	cargo run -- $(ARGS)

build: ## Debug build
	cargo build

release: ## Optimized build
	cargo build --release

test: ## Run the tests
	cargo test --workspace

lint: ## Clippy, warnings as errors
	cargo clippy --workspace --all-targets -- -D warnings

fmt: ## Format the code
	cargo fmt --all

fmt-check: ## Check formatting without changing files
	cargo fmt --all --check

check: fmt-check lint test ## Everything CI should run

icon: ## Redraw assets/icon.png and assets/zipix.ico
	cargo run --release --example icon -- assets/icon.png

screenshots: ## Retake the README screenshots in docs/screenshots (macOS)
	scripts/screenshots.sh

bundle: ## Build target/release/zipix.app (macOS)
	scripts/bundle-macos.sh

open: bundle ## Build and launch zipix.app (macOS)
	open $(APP)

install: bundle ## Copy zipix.app to /Applications (macOS)
	rm -rf "$(INSTALL_TO)/zipix.app"
	cp -R $(APP) "$(INSTALL_TO)/"
	@echo "Installed $(INSTALL_TO)/zipix.app"

update: ## Pull the latest version from GitHub and reinstall (macOS)
	git pull --ff-only
	$(MAKE) install
	@pgrep -xq zipix && echo "zipix is running: quit and reopen it to use the new version" || true

uninstall: ## Remove zipix.app from /Applications
	rm -rf "$(INSTALL_TO)/zipix.app"

clean: ## Remove build output
	cargo clean
