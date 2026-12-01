# Recipes for this repository. `just check` is the gate CI runs.

check:
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test

# crown-context-inferd as the package builds it.
build-inferd:
    cargo build --release -p crown-context-inferd
