# Canonical local task interface (RES.md 26.1). CI runs the same recipes.

set shell := ["bash", "-euo", "pipefail", "-c"]

default:
    @just --list

fmt:
    cargo fmt --all -- --check

fmt-apply:
    cargo fmt --all

check:
    cargo check --workspace --all-targets

lint:
    cargo clippy --workspace --all-targets -- -W clippy::pedantic

test:
    cargo test --workspace

docs:
    cargo doc --workspace --no-deps

bridge:
    ./bridge/build.sh

ci: fmt check lint test docs
