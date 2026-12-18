.PHONY: all test compiler
all: compiler
	./target/release/bloodc assembly $(FLAGS)
compiler:
	cargo build --locked --release --manifest-path rt/Cargo.toml
	cargo build --locked --release $(CARGO_FLAGS)
test: all
	sh tests/errors.sh
	sh tests/packages.sh
	sh tests/remote.sh
	./target/release/bloodc tests/contracts.blood
	./target/program
	./target/release/bloodc tests/advanced.blood
	./target/program
	./target/release/bloodc tests/regression.blood
	./target/program
	python3 assembly/verify.py "$(CURDIR)/target/bpack"
	python3 tests/bpack.py "$(CURDIR)/target/bpack"
	./target/release/bloodc tests/hello.blood
	./target/program
	./target/release/bloodc assembly $(FLAGS)

.PHONY: corpus
corpus: compiler
	python3 tests/corpus.py $(CORPUS)
	python3 tests/integration.py $(CORPUS)

# Run after make corpus. Use a single working directory for generated objects.
CORPUS_DIR = $(if $(CORPUS),$(CORPUS),target/corpus)
.PHONY: extensions
extensions: compiler
	mkdir -p target/tools
	./target/release/bloodc "$(CORPUS_DIR)/thorn" --driver examples/thorn-versions.blood
	cp target/program target/tools/thorn-versions
	./target/release/bloodc "$(CORPUS_DIR)/casket" --driver examples/casket-stage.blood
	cp target/program target/tools/casket-stage
	./target/release/bloodc assembly --test 'registry plan'
	./target/program
	./target/release/bloodc "$(CORPUS_DIR)/hex" --shared "$$(paste -sd, tests/hex.exports)"
	python3 tests/abi.py
	$(CC) -std=c11 -Wall -Wextra -Werror -Itarget tests/exports.c -Ltarget -lblood -lm -o target/native-check
	LD_LIBRARY_PATH="$(CURDIR)/target" ./target/native-check

.PHONY: wasm-runtime hex-wasm
wasm-runtime:
	cargo build --locked --manifest-path rt/Cargo.toml --target wasm32-unknown-unknown --release

hex-wasm: compiler wasm-runtime
	./target/release/bloodc "$(CORPUS_DIR)/hex" --wasm --shared "$$(LC_ALL=C comm -23 tests/hex.exports tests/hex.audio.exports | paste -sd, -)"
	mv target/libblood.wasm target/studio.wasm
	./target/release/bloodc "$(CORPUS_DIR)/hex" --wasm --shared "$$(paste -sd, tests/hex.audio.exports)"
	mv target/libblood.wasm target/annotate-sfx.wasm

.PHONY: wasm-test casket casket-test
wasm-test: hex-wasm
	bun tests/wasm.mjs

casket: compiler
	./target/release/bloodc "$(CORPUS_DIR)/casket" --entry cli/main.blood
	cp target/program target/casket

CASKET_TESTS ?= target/upstream-casket/tests
CASKET_SUITES ?= validation integration lifetime race
casket-test: casket
	@set -e; for suite in $(CASKET_SUITES); do \
		python3 "$(CASKET_TESTS)/$$suite.py" "$(CURDIR)/target/casket"; \
	done

THERMITE_DIR ?= target/upstream-thermite
.PHONY: thermite-test upstream-test thorn-test
thermite-test: compiler
	python3 tests/thermite.py "$(CORPUS_DIR)/thermite" "$(THERMITE_DIR)"
	THERMITE_SCRATCH="$(CURDIR)/target/semantics" bun "$(THERMITE_DIR)/blood/semantics/run.mjs" --blood "$(CURDIR)/target/thermite"

upstream-test: compiler
	python3 tests/upstream.py --corpus "$(CORPUS_DIR)" --fixtures "$(THERMITE_DIR)" $(UPSTREAM_FLAGS)

thorn-test: compiler
	bash tests/thorn.sh
