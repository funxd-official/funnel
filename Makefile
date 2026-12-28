# Funnel — common tasks. Run `make` (or `make help`) to list them.

# Use cargo from PATH, falling back to rustup's default location.
CARGO ?= $(shell command -v cargo 2>/dev/null || echo $(HOME)/.cargo/bin/cargo)
APP   := funnel-desktop

.DEFAULT_GOAL := help
.PHONY: help run dev build test test-live e2e e2e-offline reflect fmt lint check mac windows linux install uninstall icons screenshot clean

help: ## Show this list
	@grep -E '^[a-z0-9-]+:.*?## ' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[33mmake %-14s\033[0m %s\n", $$1, $$2}'

# ---------------------------------------------------------------- run

run: ## Run the app (release build, fast)
	$(CARGO) run --release -p $(APP)

dev: ## Run the app (debug build) with throw-away data in ./.funnel-dev
	FUNNEL_HOME=$(CURDIR)/.funnel-dev FUNNEL_SECRETS=memory $(CARGO) run -p $(APP)

build: ## Release build for this machine → target/release/funnel
	$(CARGO) build --release -p $(APP)

# ---------------------------------------------------------------- quality

test: ## Unit + integration tests (no network)
	$(CARGO) test --workspace

test-live: ## Live HTTP / gRPC / WebSocket / reflection tests (needs internet)
	$(CARGO) test -p funnel-infrastructure --test network -- --ignored --test-threads=1

e2e: ## Every feature in the real app, scripted (opens windows; needs internet)
	$(CARGO) build -p $(APP) --features screenshot
	python3 scripts/e2e.py

e2e-offline: ## Same, only the cases that need no internet
	$(CARGO) build -p $(APP) --features screenshot
	python3 scripts/e2e.py --offline

reflect: ## List a gRPC server's services: make reflect ADDR=localhost:8081
	@test -n "$(ADDR)" || (echo "usage: make reflect ADDR=host:port" && exit 1)
	FUNNEL_REFLECT=$(ADDR) $(CARGO) test -p funnel-infrastructure --test network reflection -- --ignored --nocapture

fmt: ## Format the code
	$(CARGO) fmt --all

lint: ## rustfmt check + clippy (warnings are errors), like CI
	$(CARGO) fmt --all --check
	$(CARGO) clippy --workspace --all-targets -- -D warnings
	$(CARGO) clippy -p $(APP) --features screenshot -- -D warnings

check: lint test ## Everything CI runs: lint + tests

# ---------------------------------------------------------------- packaging

mac: ## Funnel.app for any Mac (Apple Silicon + Intel) → dist/*.zip
	./scripts/build-macos.sh

windows: ## Funnel for Windows x64 → dist/*.zip (on a Mac: cross-builds, needs mingw-w64)
ifeq ($(OS),Windows_NT)
	powershell -ExecutionPolicy Bypass -File scripts/build-windows.ps1
else
	./scripts/build-windows.sh
endif

linux: ## Funnel for Linux → dist/*.zip and dist/*.tar.gz
	./scripts/build-linux.sh

install: ## Install Funnel from dist/ to ~/.local (binary, desktop shortcut, icon)
	@test -f dist/linux/Funnel/funnel || { echo "Run 'make linux' first to build Funnel." >&2; exit 1; }
	install -Dm755 dist/linux/Funnel/funnel "$(HOME)/.local/bin/funnel"
	install -Dm644 dist/linux/Funnel/funnel.desktop "$(HOME)/.local/share/applications/funnel.desktop"
	install -Dm644 dist/linux/Funnel/funnel.png "$(HOME)/.local/share/icons/hicolor/256x256/apps/funnel.png"
	install -Dm644 dist/linux/Funnel/funnel.png "$(HOME)/.local/share/pixmaps/funnel.png"
	@command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$(HOME)/.local/share/applications" 2>/dev/null || true
	@echo "✓ Funnel installed to $(HOME)/.local/bin/funnel"

uninstall: ## Remove Funnel from ~/.local
	rm -f "$(HOME)/.local/bin/funnel"
	rm -f "$(HOME)/.local/share/applications/funnel.desktop"
	rm -f "$(HOME)/.local/share/icons/hicolor/256x256/apps/funnel.png"
	rm -f "$(HOME)/.local/share/pixmaps/funnel.png"
	@command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$(HOME)/.local/share/applications" 2>/dev/null || true
	@echo "✓ Funnel uninstalled from ~/.local"

icons: ## Regenerate the app icons (.icns, .ico) from the F-corong mark in ui/brand.rs
	./scripts/make-icons.sh

screenshot: ## Screenshot for UI checks: make screenshot SCRIPT=sample,send OUT=shot.png
	$(CARGO) build -p $(APP) --features screenshot
	FUNNEL_HOME=$(CURDIR)/.funnel-shot FUNNEL_SECRETS=memory FUNNEL_SCREENSHOT=$(or $(OUT),shot.png) \
		FUNNEL_SCRIPT=$(SCRIPT) ./target/debug/funnel
	@rm -rf $(CURDIR)/.funnel-shot

clean: ## Remove build output (target/, dist/, dev data)
	$(CARGO) clean
	rm -rf dist .funnel-dev .funnel-shot
