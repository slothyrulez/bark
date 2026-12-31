.DEFAULT_GOAL := help
# .cargo/config.toml names kache. Without it, or if this is set to nothing, Cargo builds on its own.
RUSTC_WRAPPER ?= $(shell command -v kache || true)
export RUSTC_WRAPPER
.PHONY: help doctor build install test test-ci gates audit audit-first licenses unused hooks watch clippy fmt fmt-check mutants mutants-test end-nodes-test secrets-test fuzz boxes

help: ## List targets
	@awk 'BEGIN {FS = ":.*## "} /^[a-z-]+:.*## / {printf "  %-13s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

doctor: ## Check the tools the build and gates need
	@ok=1; \
	for tool in kache cargo-nextest bacon cargo-audit cargo-deny cargo-machete cargo-mutants cargo-fuzz gitleaks; do \
		if command -v $$tool >/dev/null 2>&1; then echo "  ok       $$tool"; \
		else echo "  missing  $$tool"; ok=0; fi; \
	done; \
	command -v strace >/dev/null 2>&1 && echo "  ok       strace" || echo "  missing  strace (apt install strace): a test of the link watches its traffic with it"; \
	if [ $$ok = 0 ]; then \
		echo "install: cargo install --locked kache@2.5.1 cargo-nextest@0.9.154 bacon@3.27.0 cargo-audit@0.23.0 cargo-deny@0.22.3 cargo-machete@0.10.1 cargo-mutants@27.1.0 cargo-fuzz@0.13.2"; \
		echo "gitleaks 8.30.1: https://github.com/gitleaks/gitleaks/releases"; \
		echo "(kache is .cargo/config.toml's rustc-wrapper; make goes without it; run cargo itself with RUSTC_WRAPPER= set)"; \
		exit 1; \
	fi

build: audit-first ## Build the whole workspace, after the advisories
	cargo build --workspace

# bark comes last, because it needs the others. With --force, because Cargo does not replace a program that
# install.sh put there.
install: export BARK_COMMIT = $(shell git describe --always --dirty --abbrev=7 --exclude '*')
install: audit-first ## Install bark for this user, in ~/.cargo/bin, after the advisories
	set -e; for extension in extensions/*/; do cargo install --locked --force --path "$$extension"; done
	cargo install --locked --force --path crates/bark

test: ## Run all tests (nextest)
	scripts/end-nodes.sh cargo nextest run --workspace

test-ci: ## Run all tests strictly (no fail-fast, no retries), for chasing flakes
	scripts/end-nodes.sh cargo nextest run --workspace --profile ci

gates: fmt-check audit licenses clippy test ## The gates: formatting, advisories, licenses, clippy, tests (run by the pre-push hook)

# Without --no-fetch it also asks crates.io which versions were withdrawn: the copy on disk may be months old. It asks
# without an end where crates.io does not answer, so curl tries that first.
audit: ## Check Cargo.lock against the RustSec advisories (ignores: .cargo/audit.toml)
	@if cargo audit update-db >/dev/null \
		&& curl -fsS --max-time 10 -o /dev/null https://index.crates.io/config.json; then set --; \
	else echo "(no answer: checking against what is on disk, and maybe not for withdrawn versions)"; set -- --no-fetch; fi; \
	cargo audit "$$@" --deny unsound --deny yanked

# Before anything is compiled. `make install` needs only Rust and a C compiler, so without cargo-audit it goes on.
audit-first:
	@if command -v cargo-audit >/dev/null 2>&1; then $(MAKE) --no-print-directory audit; \
	else echo "(no cargo-audit here: the libraries are not checked against known advisories)"; fi

licenses: ## Check the licenses of all libraries, and that they come from crates.io (deny.toml)
	@list() { sed -n "/^$$2 = \[/,/^\]/{s/^$$2 =//;s/#.*//;p;}" $$1 | tr -s '][, \t' '\n' | sed '/^$$/d' | sort; }; \
	[ -n "$$(list deny.toml allow)" ] && [ "$$(list deny.toml allow)" = "$$(list about.toml accepted)" ] \
		|| { echo "deny.toml and about.toml do not list the same licenses"; exit 1; }
	cargo deny --log-level error check licenses bans sources

unused: ## Look for libraries that bark does not use any more; run it before a release
	cargo machete

hooks: ## Enforce the gates on every push (.githooks/pre-push); once per clone, and when that file changes
	@scripts/hooks.sh

watch: ## TDD watch loop (bacon; default job = test)
	bacon

clippy: ## Lint (warnings are errors)
	cargo clippy --workspace --all-targets -- -D warnings

fmt: ## Format the workspace
	cargo fmt --all

fmt-check: ## Verify formatting
	cargo fmt --all -- --check

mutants: ## Mutation tests on the changed code of proto, files, store and link (or ARGS="--file crates/…")
	scripts/mutants.sh $(ARGS)

fuzz: ## Fuzz what reads another machine's bytes, FUZZ_SECONDS=60 per target (or ARGS="frame")
	scripts/fuzz.sh $(ARGS)

boxes: ## Many machines in Docker that are killed and cut off while they send messages (BOXES=5 BOXES_SECONDS=60)
	cargo test --package bark --test boxes -- --ignored --nocapture

mutants-test: ## Test scripts/mutants.sh itself; run it when the script changes
	scripts/mutants-test.sh

end-nodes-test: ## Test scripts/end-nodes.sh, which test and test-ci run in; run it when the script changes
	scripts/end-nodes-test.sh

secrets-test: ## Test scripts/secrets.sh and the push hook; run it when one of them changes
	scripts/secrets-test.sh
