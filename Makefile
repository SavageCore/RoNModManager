FLATPAK_ID           := uk.savagecore.ronmodmanager
FLATPAK_MANIFEST     := packaging/flatpak/$(FLATPAK_ID).yml
FLATPAK_GPG_KEY      := 65A3B75AC7807CC569F4730F26970A50720B91A6
FLATPAK_GPG_PUB      := packaging/flatpak/ronmodmanager-flatpak.gpg
FLATPAK_LOCAL_REMOTE := ronmodmanager-local
CARGO_MANIFEST   := src-tauri/Cargo.toml

# Use ccache for faster local rebuilds (set RUSTC_WRAPPER= to override)
export RUSTC_WRAPPER := ccache

.PHONY: help install deps dev dev-xwayland dev-devtools build build-fast build-frontend release \
        userscript-build userscript-upload \
        lint format check lint-frontend lint-backend fmt-backend clippy lint-all \
        test-frontend test-backend test \
        screenshots screenshots-build screenshots-force screenshots-wizard \
        vendor flatpak-deps update-appstream flatpak-build flatpak-build-clean flatpak-build-fast flatpak-bundle flatpak-install flatpak-install-remote flatpak-run flatpak \
        clean watch

help: ## Show available targets
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "\033[36m%-20s\033[0m %s\n", $$1, $$2}'

# ── Dependencies ──────────────────────────────────────────────────────────────

install: ## Install npm dependencies
	npm install

# Locked npm dependencies, re-installed only when the lockfile or package.json
# changes (npm ci fails fast if the two are inconsistent - that means the lock
# is stale and needs `npm install`, not a release build on top of it).
node_modules/.package-lock-stamp: package-lock.json package.json
	npm ci
	@touch $@

userscript/node_modules/.package-lock-stamp: userscript/package-lock.json userscript/package.json
	cd userscript && npm ci
	@touch $@

deps: node_modules/.package-lock-stamp ## Ensure locked npm dependencies are installed (skipped when in sync)

src-tauri/vendor/.cargo-lock-stamp: src-tauri/Cargo.lock src-tauri/Cargo.toml
	cargo fetch --manifest-path $(CARGO_MANIFEST)
	cd src-tauri && cargo vendor vendor > .cargo/config.toml
	@touch $@

vendor: src-tauri/vendor/.cargo-lock-stamp ## Vendor Cargo dependencies (auto-skipped if Cargo.lock unchanged)

# ── Development ───────────────────────────────────────────────────────────────

dev: ## Run Tauri dev (Wayland-compatible, software rendering)
	WEBKIT_DISABLE_DMABUF_RENDERER=1 LIBGL_ALWAYS_SOFTWARE=1 npm run tauri dev

dev-xwayland: ## Run Tauri dev via XWayland (full window state persistence)
	GDK_BACKEND=x11 npm run tauri dev

dev-devtools: ## Run Tauri dev with the web inspector open (RUST_DEVTOOLS=1)
	RUST_DEVTOOLS=1 $(MAKE) dev

watch: dev ## Watch for changes and rebuild Tauri application

# ── Build ─────────────────────────────────────────────────────────────────────

build: deps ## Build the full Tauri application (release, bundles)
	npm run tauri build

build-fast: deps ## Build with fast profile, no bundles (iteration builds)
	TAURI_BUNDLE_TARGETS=none npm run tauri -- build --no-bundle -- --profile release-fast

build-frontend: deps ## Build only the Svelte frontend with Vite
	npm run build

release: deps ## Release build signed via dotenvx (requires .env with signing keys, DOTENV_KEYS_FILE to point at .env.keys outside the repo)
	npm run release

# ── Userscript ────────────────────────────────────────────────────────────────

userscript-build: userscript/node_modules/.package-lock-stamp ## Build the Violentmonkey userscript into userscript/dist
	cd userscript && npm run build

userscript-upload: userscript-build ## Rebuild + upload the userscript to the latest GitHub release (requires gh auth)
	gh release upload $$(gh release view --json tagName -q .tagName) userscript/dist/*.user.js --clobber

# ── Lint & Format ─────────────────────────────────────────────────────────────

lint: ## Check formatting with Oxfmt and lint with Oxlint (frontend)
	npm run lint

format: ## Auto-format all files with Oxfmt
	npm run format

check: ## Run svelte-check for TypeScript/Svelte type checking
	npm run check

lint-frontend: lint check ## Run all frontend lint checks (Oxfmt + Oxlint + svelte-check)

lint-backend: ## Run cargo fmt check + clippy on the Rust backend
	cargo fmt --manifest-path $(CARGO_MANIFEST) -- --check
	cargo clippy --manifest-path $(CARGO_MANIFEST) --all-targets --all-features -- -D warnings

fmt-backend: ## Auto-format the Rust backend with cargo fmt
	cargo fmt --manifest-path $(CARGO_MANIFEST)

clippy: ## Run cargo clippy on the Rust backend
	cargo clippy --manifest-path $(CARGO_MANIFEST) --all-targets --all-features -- -D warnings

lint-all: lint-frontend lint-backend ## Run all linters (frontend + backend)

format-all: format fmt-backend ## Auto-format all code (frontend + backend)

# ── Test ──────────────────────────────────────────────────────────────────────

test-frontend: ## Run Vitest unit tests
	npm run test:unit

test-backend: ## Run Rust tests with cargo test
	cargo test --manifest-path $(CARGO_MANIFEST)

test: test-frontend test-backend ## Run all tests (frontend + backend)

coverage-frontend: ## Run Vitest with coverage thresholds
	npm run test:unit:coverage

coverage-backend: ## Run Rust tests with llvm-cov line-coverage gate (requires cargo-llvm-cov)
	cargo llvm-cov --manifest-path $(CARGO_MANIFEST) --lib --fail-under-lines 55 --summary-only

# ── Screenshots ───────────────────────────────────────────────────────────────

screenshot: screenshots ## Take light + dark screenshots

screenshots: ## Take light + dark screenshots (rebuild with make screenshots-build if Rust changed)
	node scripts/take-screenshots.mjs

screenshots-force: ## Retake all screenshots, keeping everything (bypass unchanged check)
	SCREENSHOT_FORCE=1 node scripts/take-screenshots.mjs

# Only the first-run setup shot: it is the one image that is not a page, and the
# plan cannot always see it (keep this in mind after committing a tour change).
# Close the dev app first - it holds vite's port and the single-instance lock.
screenshots-wizard: ## Retake just the first-run setup shot
	WIZARD_PASS=1 SCREENSHOT_FORCE=1 node scripts/take-screenshots.mjs

screenshots-build: ## Build debug binary then take screenshots (run after Rust changes)
	cargo build --manifest-path $(CARGO_MANIFEST)
	node scripts/take-screenshots.mjs

# ── Flatpak ───────────────────────────────────────────────────────────────────

update-appstream: ## Update AppStream releases in metainfo from git history (requires git-cliff)
	git cliff --config packaging/flatpak/cliff-appstream.toml > /tmp/appstream-releases.xml
	python3 -c "\
import re; \
content = open('packaging/flatpak/$(FLATPAK_ID).metainfo.xml').read(); \
releases = open('/tmp/appstream-releases.xml').read().rstrip(); \
open('packaging/flatpak/$(FLATPAK_ID).metainfo.xml', 'w').write(re.sub(r'  <releases>.*?  </releases>', releases, content, flags=re.DOTALL))"

flatpak-deps: ## Install Flatpak runtimes and SDK extensions (run once)
	flatpak remote-add --if-not-exists flathub https://flathub.org/repo/flathub.flatpakrepo
	flatpak install -y flathub \
		org.gnome.Platform//50 \
		org.gnome.Sdk//50 \
		org.freedesktop.Sdk.Extension.node24//25.08 \
		org.freedesktop.Sdk.Extension.rust-stable//25.08

flatpak-build-clean: ## Build Flatpak from scratch (run vendor first)
	flatpak-builder --force-clean --delete-build-dirs --user --install-deps-from=flathub \
		--gpg-sign=$(FLATPAK_GPG_KEY) \
		--repo=flatpak-repo build-dir $(FLATPAK_MANIFEST)

flatpak-build: deps vendor flatpak-build-clean ## Build Flatpak from local repo (deps + vendor ensured first)

flatpak-build-fast: deps vendor ## Build Flatpak incrementally (keeps build dirs, uses ccache)
	flatpak-builder --user --keep-build-dirs --ccache --install-deps-from=flathub \
		--gpg-sign=$(FLATPAK_GPG_KEY) \
		--repo=flatpak-repo build-dir $(FLATPAK_MANIFEST)

flatpak-bundle: ## Export a .flatpak bundle from the local repo
	flatpak build-bundle \
		--gpg-sign=$(FLATPAK_GPG_KEY) \
		--gpg-keys=$(FLATPAK_GPG_PUB) \
		flatpak-repo ronmodmanager.flatpak $(FLATPAK_ID) master

flatpak-install: ## Install the locally built Flatpak via a local OSTree remote (pins Origin to ronmodmanager-local, opts out of auto-updates)
	@echo "WARNING: this pins Origin to '$(FLATPAK_LOCAL_REMOTE)' - 'flatpak update' will no longer track the official remote. Run 'make flatpak-install-remote' to switch back."
	flatpak remote-add --user --if-not-exists --no-gpg-verify \
		$(FLATPAK_LOCAL_REMOTE) "file://$(CURDIR)/flatpak-repo"
	flatpak remote-modify --user --no-gpg-verify \
		--url="file://$(CURDIR)/flatpak-repo" \
		$(FLATPAK_LOCAL_REMOTE)
	-flatpak uninstall --user -y $(FLATPAK_ID)
	flatpak install --user -y $(FLATPAK_LOCAL_REMOTE) $(FLATPAK_ID)

flatpak-install-remote: ## Switch back to the official GitHub Pages remote (restores 'flatpak update')
	-flatpak uninstall --user -y $(FLATPAK_ID)
	flatpak remote-add --user --if-not-exists \
		--gpg-import=$(FLATPAK_GPG_PUB) \
		ronmodmanager https://savagecore.github.io/RoNModManager/
	flatpak install --user -y ronmodmanager $(FLATPAK_ID)

flatpak-run: ## Run the installed Flatpak
	flatpak run $(FLATPAK_ID)

flatpak: deps vendor update-appstream flatpak-build-clean flatpak-install ## Full local Flatpak pipeline (deps → vendor → appstream → build → install)

# ── Clean ─────────────────────────────────────────────────────────────────────

clean: ## Remove build artifacts
	rm -rf build .svelte-kit build-dir flatpak-repo ronmodmanager.flatpak .flatpak-builder/build/
	cargo clean --manifest-path $(CARGO_MANIFEST)

dev-to-prod: # Copy dev config and mods to production
	python scripts/copy_dev_to_prod.py
