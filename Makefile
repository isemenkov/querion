export UID := $(shell id -u)
export GID := $(shell id -g)

DEV := docker compose run --rm dev
GUI := docker compose run --rm gui
MUTANTS_MEM_PERCENT ?= 90

.DEFAULT_GOAL := help
.PHONY: help build test lint fmt deny ci test-health bench deps-check mutants run shell gui-shell docker-build clean-target clean

help: ## List targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  %-12s %s\n", $$1, $$2}'

build: ## Debug build of the workspace
	$(DEV) cargo build --workspace --all-targets

test: ## Run the tests
	$(DEV) cargo nextest run --workspace --no-tests=warn

lint: ## fmt check and clippy
	$(DEV) sh -c 'cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings'

fmt: ## Format the code
	$(DEV) cargo fmt --all

deny: ## License, advisory, ban and source checks
	$(DEV) cargo deny check

ci: ## Format, then every check: clippy, tests, doc tests, cargo deny
	$(DEV) sh -c 'cargo fmt --all \
		&& cargo clippy --locked --workspace --all-targets -- -D warnings \
		&& cargo nextest run --locked --workspace --profile ci --no-tests=warn \
		&& cargo test --locked --workspace --doc \
		&& cargo deny check'

test-health: ## Time the checks, run the tests RUNS (10) times under load, report flaky and slow tests
	$(DEV) docker/test-health.sh $(or $(RUNS),10)

bench: ## Large-file benchmarks of the text core: ARGS="..."
	$(DEV) cargo bench -p glyph-bench $(ARGS)

deps-check: ## Report advisories and duplicate dependencies
	$(DEV) sh -c 'cargo deny check advisories && cargo tree --workspace --duplicates'

mutants: ## Mutation run over the pure crates, memory capped at MUTANTS_MEM_PERCENT (90)% of the host's: ARGS="..."
	@kib=$$(awk -v p=$(MUTANTS_MEM_PERCENT) '/^MemTotal:/ { printf "%d", $$2 * p / 100 }' /proc/meminfo); \
	echo "memory limit $$(awk -v k=$$kib 'BEGIN { printf "%.1f", k / 1048576 }') GiB ($(MUTANTS_MEM_PERCENT)% of the host's), no swap"; \
	MUTANTS_MEM=$${kib}k docker compose run --rm mutants docker/mutants.sh $(ARGS)

run: ## Run the editor on the host Wayland session: ARGS="<file>"
	$(GUI) cargo run -p glyph -- $(ARGS)

shell: ## Shell in the dev container
	$(DEV) bash

gui-shell: ## Shell in the container with the host Wayland socket
	$(GUI) bash

docker-build: ## Rebuild the dev images
	docker compose build

clean-target: ## Empty the target volume, keep downloads
	$(DEV) sh -c 'rm -rf "$$CARGO_TARGET_DIR"/* "$$CARGO_TARGET_DIR"/.[!.]*'
	rm -rf target

clean: ## Remove all build caches
	docker compose down --volumes
	rm -rf target
