.PHONY: help check fmt lint test script-tests deny lengths comments pins docs plugin crate-age tools-outdated hooks-install

SHELL := bash
.SHELLFLAGS := -Eeuo pipefail -c
.DEFAULT_GOAL := help

TEST_HOME := $(CURDIR)/target/test-home
REAL_CARGO_HOME := $(or $(CARGO_HOME),$(HOME)/.cargo)
REAL_RUSTUP_HOME := $(or $(RUSTUP_HOME),$(HOME)/.rustup)
BIN := node_modules/.bin

help: ## Show the targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | sed -E 's/^([a-z-]+):.*## /\1\t/'

check: lengths comments pins docs plugin fmt lint test script-tests ## Run every check that works offline

plugin: ## Test and check the plugin contract
	python3 -I scripts/test/check-plugin-test.py
	python3 -I scripts/check-plugin.py

script-tests:
	python3 -I scripts/test/check-tested-tree-test.py
	python3 -I scripts/test/check-ci-skip-test.py

fmt: ## Check Rust formatting; fix with cargo fmt --all
	cargo fmt --all -- --check

lint: ## Run clippy with warnings denied
	cargo clippy --locked --all-targets -- -D warnings

test: ## Run tests with nextest and an empty home under target/
	rm -rf "$(TEST_HOME)"
	mkdir -p "$(TEST_HOME)"
	env -u CODEX_HOME CARGO_HOME="$(REAL_CARGO_HOME)" RUSTUP_HOME="$(REAL_RUSTUP_HOME)" \
		HOME="$(TEST_HOME)" XDG_CONFIG_HOME="$(TEST_HOME)" XDG_STATE_HOME="$(TEST_HOME)" XDG_DATA_HOME="$(TEST_HOME)" \
		bash -c 'for name in $$(compgen -e); do case "$$name" in CLAUDE*) unset "$$name";; esac; done; \
		if ! cargo nextest --version >/dev/null 2>&1; then \
		echo "cargo-nextest is required to run tests; install it with: cargo install --locked cargo-nextest" >&2; exit 1; fi; \
		cargo nextest run --locked'
	@if [[ -n "$$(ls -A "$(TEST_HOME)")" ]]; then echo "tests wrote under $(TEST_HOME):" >&2; find "$(TEST_HOME)" >&2; exit 1; fi

deny: ## Check advisories, licenses, bans, and sources
	cargo deny --locked check

lengths: ## Test and run the file length gate; set BASE_REF to forbid baseline growth
	bash scripts/test/check-lengths-test.sh
	bash scripts/check-lengths.sh $${BASE_REF:+--base-ref "$$BASE_REF"}

comments: ## Test and run the code comment gate
	python3 -I scripts/test/check-comments-test.py
	python3 -I scripts/check-comments.py

pins: ## Test and run the action pin gate and the tool pin consistency check
	python3 -I scripts/test/check-workflow-pins-test.py
	python3 -I scripts/check-workflow-pins.py

docs: ## Check Markdown with Prettier and markdownlint; needs npm ci --ignore-scripts
	@test -x $(BIN)/prettier -a -x $(BIN)/markdownlint-cli2 || { echo "run npm ci --ignore-scripts first" >&2; exit 1; }
	$(BIN)/prettier --check "**/*.md"
	$(BIN)/markdownlint-cli2 "**/*.md"

crate-age: ## Fail on crate versions newer than 24 hours since BASE_REF, default origin/master
	python3 -I scripts/test/check-crate-age-test.py
	python3 -I scripts/check-crate-age.py "$${BASE_REF:-origin/master}"

tools-outdated: ## Fail when a pinned tool or action is behind its latest release
	bash scripts/tools-outdated.sh

hooks-install: ## Use .githooks for this clone
	git config --local core.hooksPath .githooks
