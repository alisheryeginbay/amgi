# Everyday tasks. Each one rebuilds only what changed since the last run.
#   make           build the core and the web page if needed, then run the app
#   make dev       same, but serve the page from Vite with live reload
#   make build     build everything without running
#   make test      core and web tests
#   make bundle    build target/bundle/Amgi.app
#   make install   build Amgi.app and put it in /Applications
# PROFILE=debug builds the Rust core without optimizations (faster to compile).

PROFILE ?= release
WEB_OUT := app/Sources/AmgiKit/Web/index.html
WEB_SRC := $(shell find web/src -type f) web/index.html web/vite.config.ts \
	web/svelte.config.js web/tsconfig.json web/node_modules/.installed

.PHONY: run dev build core web test bundle install

run: build
	swift run --package-path app

dev: core $(WEB_OUT)
	@(cd web && exec bun --bun vite --strictPort) & vite=$$!; \
	trap 'kill $$vite 2>/dev/null' EXIT; \
	AMGI_WEB_URL=http://localhost:5173 swift run --package-path app

build: core web
	swift build --package-path app

# Cargo tracks the core's sources itself, and a no-op build takes under a second.
core:
	@scripts/build-core.sh $(PROFILE)

web: $(WEB_OUT)

$(WEB_OUT): $(WEB_SRC)
	@scripts/build-web.sh

web/node_modules/.installed: web/bun.lock
	cd web && bun install --frozen-lockfile && touch node_modules/.installed

test:
	cargo test
	cd web && bun test

bundle:
	scripts/bundle.sh

install:
	scripts/install.sh
