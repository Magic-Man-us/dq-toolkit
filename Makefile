.PHONY: all build release clean check test fmt lint rebuild bench bench-store plugin deploy refresh audit install-hooks test-install

CARGO := cargo
PLUGIN_VERSION = $(shell sed -n 's/^  "version": "\([^"]*\)".*/\1/p' .claude-plugin/plugin.json)
CACHE_DIR = $(HOME)/.claude/plugins/cache/local/dq-toolkit/$(PLUGIN_VERSION)

all: build

# Supply-chain gate: refuse to build/ship if a dependency has a known advisory, is
# yanked, uses a wildcard version, or comes from a source other than crates.io.
# build/release/plugin depend on it, so a compromised dep blocks the artifact.
audit:
	@command -v cargo-deny >/dev/null 2>&1 || { \
		echo "cargo-deny not installed — run: cargo install cargo-deny --locked"; exit 1; }
	$(CARGO) deny check

# Point git at the tracked .githooks/ dir so the pre-push supply-chain check runs.
# Run once per clone.
install-hooks:
	@git config core.hooksPath .githooks
	@echo "git hooks installed (core.hooksPath = .githooks)"

build: audit
	$(CARGO) build --workspace

release: audit
	$(CARGO) build --workspace --release

clean:
	$(CARGO) clean
	@rm -rf bin/dq-*

check:
	$(CARGO) check --workspace

test:
	$(CARGO) test --workspace

# A fresh plugin install ends its first session with docs loaded and embedded (needs a build).
test-install:
	$(CARGO) build --workspace
	scripts/test-fresh-install.sh target/debug

fmt:
	$(CARGO) fmt --all

lint: fmt
	$(CARGO) clippy --workspace -- -D warnings

rebuild: clean build

# Speed-regression gate: unified-store query latency checked against a fixed p95
# budget (exits non-zero on a breach). Needs ~/.local/share/dq/code.db (dq-sql rebuild).
bench: bench-store

bench-store:
	@python3 scripts/bench.py

plugin: audit
	@echo "Building dq-scan + dq-sql + dq-mcp + dq-ingest..."
	@mkdir -p bin
	@$(CARGO) build --release -p dq-scan -p dq-sql -p dq-mcp -p dq-ingest
	@rm -f bin/dq-scan bin/dq-sql bin/dq-mcp bin/dq-ingest
	@cp target/release/dq-scan bin/dq-scan
	@cp target/release/dq-sql bin/dq-sql
	@cp target/release/dq-mcp bin/dq-mcp
	@cp target/release/dq-ingest bin/dq-ingest
	@chmod +x bin/dq-scan bin/dq-sql bin/dq-mcp bin/dq-ingest
	@echo ""
	@ls -lh bin/dq-*
	@echo ""
	@echo "Plugin ready. Run 'make deploy' to sync to plugin cache."

refresh:
	@$(CARGO) build --release -p dq-ingest -p dq-sql -p dq-scan >/dev/null 2>&1
	@target/release/dq-scan refresh || true
	@changed=$$(target/release/dq-ingest refresh --all --print-changed --docs-root "$$(pwd)"); \
	if [ -n "$$changed" ]; then \
		echo "refreshed docs:"; echo "$$changed" | sed 's/^/  - /'; \
		$(MAKE) deploy && target/release/dq-sql rebuild --docs-root "$$(pwd)"; \
	else \
		echo "docs current; indexing code"; \
		target/release/dq-sql index; \
	fi

deploy: plugin
	@test -n "$(PLUGIN_VERSION)" || { echo "Missing plugin version"; exit 1; }
	@if [ -d "$(CACHE_DIR)" ]; then \
		rsync -a --delete bin/ $(CACHE_DIR)/bin/; \
		rsync -a --delete config/ $(CACHE_DIR)/config/; \
		rsync -a --delete hooks/ $(CACHE_DIR)/hooks/; \
		rsync -a --delete scripts/ $(CACHE_DIR)/scripts/; \
		rsync -a --delete skills/ $(CACHE_DIR)/skills/; \
		rsync -a --delete agents/ $(CACHE_DIR)/agents/; \
		rsync -a --delete .claude-plugin/ $(CACHE_DIR)/.claude-plugin/; \
		echo "Synced to plugin cache. Run /reload-plugins in active sessions."; \
	else \
		echo "No plugin cache found at $(CACHE_DIR)"; \
		echo "Install plugin first: claude plugin install dq-toolkit@local --scope user"; \
	fi
