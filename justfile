default: all

fmt:
    cargo fmt --all

check:
    cargo check --workspace

clippy:
    cargo clippy --workspace --all-targets -- -D warnings

coverage:
    ./bin/coverage

# How many mutants to test at once.
mutants_jobs := "4"

# Passes any arguments on to cargo-mutants.
mutants *args:
    #!/usr/bin/env bash
    set -uo pipefail
    cargo mutants --timeout-multiplier 3 -j{{ mutants_jobs }} {{ args }}
    rc=$?
    # 3 = timeouts (infinite loops from mutants, still caught). cargo-mutants
    # returns it even when other mutants were missed, which is otherwise 2, so
    # check for those too.
    if [ "$rc" -eq 3 ]; then
        if [ -s mutants.out/missed.txt ]; then
            exit 2
        fi
        exit 0
    fi
    exit "$rc"

# Times searches in a release build. Compare runs on the same idle machine.
bench:
    cargo bench --bench search

all: fmt clippy coverage

install:
    cargo install --locked --path .
