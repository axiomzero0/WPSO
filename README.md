# WPSO an Whole-Program Superoptimization System (initial implementation)

WPSO is a static, proof-conscious superoptimizer. This repository
implements the WPSO architecture (WPSO-Design.md) for its first-stage
input family: the Tether intermediate representation (TIR) of the
Tether 0.1 compiler. The engineering standard is RES.md.

## What runs today

`.tth` sources -> Tether frontend -> TIR-TXT-1 (`bridge/tir_dump.cpp`)
-> `wpso` -> gate-checked TIR-TXT-1 + report.

Per basic block: parse and verify; build one e-graph over the block's
pure dataflow (checked operations contribute a wrapped-result node
and a trap-flag node); saturate with the 72-rule verified catalog
under explicit budgets; extract least-cost representatives; rebuild
with pinned instructions in original order; fold decided branches;
admit only through the acceptance gate (structural re-verification
plus lockstep differential simulation).

## Build and validate

    rustup toolchain install 1.100.1
    cargo build --release
    cargo test --workspace
    ./bridge/build.sh ../tether-compiler
    ./target/release/wpso optimize module.tir -o module.opt.tir --report r.txt

## Layout

crates/wpso-tir    TIR model, TIR-TXT-1 parser/printer, verifier
crates/wpso-core  arenas, evaluator, effect classification, job config
crates/wpso-rules verified rule catalog with proofs and property tests
crates/wpso-opt   e-graph engine, saturation, extraction, rebuild, gate
crates/wpso-cli   the wpso binary
bridge/           tir_dump.cpp: tether frontend to TIR-TXT-1
docs/             format spec, rule proofs, decisions, inventories

## Status

Implemented and tested: input adapter, verification, evaluator,
rule catalog, block e-graphs, saturation, extraction, rebuild,
acceptance gate, CLI, bridge. Unit suites: 54 tests passing.
Known open defect and deferred stages: docs/stub-inventory.md.
