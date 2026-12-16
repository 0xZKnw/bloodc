.PHONY: all test compiler
all: compiler
	./target/release/bloodc assembly $(FLAGS)
compiler:
	cargo build --locked --release --manifest-path rt/Cargo.toml
	cargo build --locked --release $(CARGO_FLAGS)
test: all
	sh tests/errors.sh
	python3 assembly/verify.py "$(CURDIR)/target/bpack"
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
