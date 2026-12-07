export UID := $(shell id -u)
export GID := $(shell id -g)

DEV := docker compose run --rm dev
GUI := docker compose run --rm gui
PROFILE := docker compose run --rm profile
PERF_ARGS ?= -e cycles:u --user-callchains -F 999 --call-graph dwarf
MUTANTS_MEM_PERCENT ?= 90

PREFIX ?= /usr/local
LOCAL ?= $(HOME)/.local
BIN ?= target/install/querion
DB_BIN ?= $(dir $(BIN))querion-db
LICENSEDIR ?= $(PREFIX)/share/licenses/querion
ICON_SIZES := 16 24 32 48 64 128 256 512

.DEFAULT_GOAL := help
.PHONY: help build test lint fmt deny ci test-mysql test-docker test-health coverage bench bench-profile bench-check deps-check release install install-system install-files desktop-caches uninstall uninstall-system uninstall-files pkg mutants run profile profile-report shell gui-shell docker-build clean-target clean

help: ## List targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  %-16s %s\n", $$1, $$2}'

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

ci: ## Format, then every check of the CI workflow: shellcheck, script tests, clippy, tests, doc tests, cargo deny
	$(DEV) docker/ci.sh

test-mysql: ## The database helper's tests against MySQL 8.4, in a container started and removed for them
	docker compose --profile mysql up -d --wait mysql
	$(DEV) env QUERION_TEST_MYSQL=mysql:3306 QUERION_TEST_MYSQL_PASSWORD=querion-test \
		cargo nextest run -p querion-db --run-ignored only -E 'test(/mysql84::/)'; \
		status=$$?; docker compose --profile mysql rm -sf mysql; exit $$status

test-docker: ## The Docker tests against a docker:dind daemon, started and removed for them with its images
	docker compose --profile test-docker up -d --wait dind
	docker compose --profile test-docker run --rm test-docker docker/test-docker.sh; \
		status=$$?; docker compose --profile test-docker rm -sf dind; \
		docker volume rm querion_dind-run querion_dind-data >/dev/null; exit $$status

test-health: ## Time the checks, run the tests RUNS (10) times under load, report flaky and slow tests
	$(DEV) docker/test-health.sh $(or $(RUNS),10)

coverage: ## Line coverage of the tests: coverage/summary.txt per crate and file, coverage/html; ARGS="..." to cargo llvm-cov nextest
	$(DEV) docker/coverage.sh $(ARGS)

bench: ## Large-file benchmarks of the text core: ARGS="..."
	$(DEV) cargo bench -p querion-bench $(ARGS)

bench-profile: ## querion-bench benches under perf into profile/: ARGS="<bench> [filter] [--hot] [--timings]" or ARGS="--all ..."
	mkdir -p profile
	docker compose run --rm bench-profile docker/bench-profile.sh $(ARGS)

bench-check: ## Typing latency against its budgets, non-zero exit on a miss
	$(DEV) env QUERION_BENCH_BUDGET=1 cargo bench -p querion-bench --bench typing -- full_

deps-check: ## Report advisories, duplicate dependencies, and the workflow and launcher pins against their newest tags
	$(DEV) sh -c 'cargo deny check advisories && cargo tree --workspace --duplicates && ci/pins.sh'

release: ## Release build copied to target/install/
	$(DEV) sh -c 'cargo build --release --locked -p querion -p querion-db \
		&& mkdir -p target/install \
		&& cp "$$CARGO_TARGET_DIR/release/querion" "$$CARGO_TARGET_DIR/release/querion-db" target/install/'

install: release ## Release build installed in LOCAL (~/.local) with desktop entry and icon
	$(MAKE) --no-print-directory install-files desktop-caches PREFIX="$(LOCAL)" DESTDIR=

install-system: ## Copy the release build to PREFIX (/usr/local), no build: sudo make install-system
	$(MAKE) --no-print-directory install-files PREFIX="$(PREFIX)"
	@if [ -z "$(DESTDIR)" ]; then $(MAKE) --no-print-directory desktop-caches PREFIX="$(PREFIX)"; fi

# The binaries are renamed into place, not overwritten: copying onto a running executable fails with ETXTBSY.
install-files:
	@for bin in "$(BIN)" "$(DB_BIN)"; do \
		test -f "$$bin" || { echo "$$bin is missing: run make release first, without sudo" >&2; exit 1; }; \
	done
	install -d "$(DESTDIR)$(PREFIX)/bin"
	install -m 0755 "$(DB_BIN)" "$(DESTDIR)$(PREFIX)/bin/.querion-db.new"
	mv -f "$(DESTDIR)$(PREFIX)/bin/.querion-db.new" "$(DESTDIR)$(PREFIX)/bin/querion-db"
	install -m 0755 "$(BIN)" "$(DESTDIR)$(PREFIX)/bin/.querion.new"
	mv -f "$(DESTDIR)$(PREFIX)/bin/.querion.new" "$(DESTDIR)$(PREFIX)/bin/querion"
	install -Dm 0644 dist/querion.desktop "$(DESTDIR)$(PREFIX)/share/applications/querion.desktop"
	install -Dm 0644 dist/icons/querion.svg "$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/querion.svg"
	for n in $(ICON_SIZES); do \
		install -Dm 0644 dist/icons/$$n.png "$(DESTDIR)$(PREFIX)/share/icons/hicolor/$${n}x$${n}/apps/querion.png" || exit 1; \
	done
	install -Dm 0644 README.md "$(DESTDIR)$(PREFIX)/share/doc/querion/README.md"
	install -Dm 0644 LICENSE "$(DESTDIR)$(LICENSEDIR)/LICENSE"
	install -Dm 0644 crates/querion-render/fonts/OFL.txt "$(DESTDIR)$(LICENSEDIR)/OFL.txt"

# gtk-update-icon-cache needs the theme's index.theme, which a user prefix usually lacks; lookup works without a cache.
desktop-caches:
	-@command -v update-desktop-database >/dev/null && update-desktop-database -q "$(PREFIX)/share/applications" || :
	-@command -v gtk-update-icon-cache >/dev/null && [ -f "$(PREFIX)/share/icons/hicolor/index.theme" ] \
		&& gtk-update-icon-cache -q "$(PREFIX)/share/icons/hicolor" || :

uninstall: ## Remove the install from LOCAL (~/.local); config, state, sessions and logs stay
	$(MAKE) --no-print-directory uninstall-files desktop-caches PREFIX="$(LOCAL)" DESTDIR=

uninstall-system: ## Remove the install from PREFIX (/usr/local): sudo make uninstall-system
	$(MAKE) --no-print-directory uninstall-files PREFIX="$(PREFIX)"
	@if [ -z "$(DESTDIR)" ]; then $(MAKE) --no-print-directory desktop-caches PREFIX="$(PREFIX)"; fi

uninstall-files:
	rm -f "$(DESTDIR)$(PREFIX)/bin/querion" "$(DESTDIR)$(PREFIX)/bin/.querion.new" \
		"$(DESTDIR)$(PREFIX)/bin/querion-db" "$(DESTDIR)$(PREFIX)/bin/.querion-db.new" \
		"$(DESTDIR)$(PREFIX)/share/applications/querion.desktop" \
		"$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/querion.svg"
	for n in $(ICON_SIZES); do rm -f "$(DESTDIR)$(PREFIX)/share/icons/hicolor/$${n}x$${n}/apps/querion.png"; done
	rm -rf "$(DESTDIR)$(PREFIX)/share/doc/querion" "$(DESTDIR)$(LICENSEDIR)"

pkg: ## Arch package of HEAD built and checked in the Arch container, to target/pkg/
	docker compose run --rm arch docker/arch/pkg.sh

mutants: ## Mutation run over the pure crates (ARGS="--changed-since last": those changed since the last run), memory capped at MUTANTS_MEM_PERCENT (90)% of the host's and each test's data at MUTANTS_TEST_MEM (2) GiB: ARGS="..."
	@kib=$$(awk -v p=$(MUTANTS_MEM_PERCENT) '/^MemTotal:/ { printf "%d", $$2 * p / 100 }' /proc/meminfo); \
	echo "memory limit $$(awk -v k=$$kib 'BEGIN { printf "%.1f", k / 1048576 }') GiB ($(MUTANTS_MEM_PERCENT)% of the host's), no swap"; \
	MUTANTS_MEM=$${kib}k docker compose run --rm -e MUTANTS_TEST_MEM mutants docker/mutants.sh $(ARGS)

run: ## Run the editor on the host Wayland session: ARGS="<file>"
	$(GUI) sh -c 'cargo build -p querion-db && exec cargo run -p querion -- "$$@"' sh $(ARGS)

profile: ## Record the release editor under perf into profile/perf.data: ARGS="<file>", PERF_ARGS="..."
	mkdir -p profile
	$(PROFILE) sh -c 'cargo build --profile profiling -p querion -p querion-db \
		&& perf record $(PERF_ARGS) -o profile/perf.data -- "$$CARGO_TARGET_DIR/profiling/querion" $(ARGS)'

profile-report: ## Open perf report on profile/perf.data
	$(PROFILE) perf report -i profile/perf.data

shell: ## Shell in the dev container
	$(DEV) bash

gui-shell: ## Shell in the container with the host Wayland socket
	$(GUI) bash

docker-build: ## Rebuild the dev and Arch images
	docker compose build
	docker compose --profile pkg build arch

clean-target: ## Empty the target volume, keep downloads
	$(DEV) sh -c 'rm -rf "$$CARGO_TARGET_DIR"/* "$$CARGO_TARGET_DIR"/.[!.]*'
	rm -rf target

clean: ## Remove all build caches
	docker compose down --volumes
	rm -rf target
