# Stub inventory and implementation status

| Component | Status |
| --- | --- |
| TIR adapter | Implemented (19 tests) |
| Evaluator / semantic profile | Implemented (exhaustive 8-bit oracle tests) |
| Rule catalog | Implemented (72 rules, per-rule property tests) |
| Block e-graphs, saturation, extraction, rebuild | Implemented |
| Acceptance gate | Implemented; the folded checked-site defect is fixed (see below) |
| Bridge dump tool | Implemented (g++ 14+, tether checkout) |
| Loop-level e-graphs (design stage 5) | Planned |
| Interprocedural search (stage 5) | Planned |
| Machine-level superoptimization (stage 7) | Planned (delegated to LLVM per the tether backend boundary) |
| Heterogeneous partitioning (stage 8) | Planned |
| Distributed/incremental (stage 9) | Planned |
| Float and cast rewrite rules | Planned (congruence merging only) |
| Clippy pedantic warnings | None: `cargo clippy --workspace --all-targets -- -W clippy::pedantic` is clean (the 9 errors that blocked `just lint` and the 42 retained warnings, all reviewed and fixed) |
| 5-review iteration cycle | Not run; declared as the immediate next step |

## Fixed defect: folded checked sites (2026-12-12)

All tests pass. Cycles 1-4 of the declared review iteration ran
(2026-12-12): cycles 1-2 fixed seven engine and gate defects, cycles
3-4 fixed the format and compliance defects below; the fifth cycle
(adversarial differential harness over random modules) remains. The differential gate rejected
rebuilt modules on blocks where a folded checked site feeds a
cond_branch; the fix landed in three parts:

1. gate.rs: block simulation now accumulates one shared value map
   across a function's blocks, so a baseline's cross-block pure
   definitions evaluate to their computed numbers instead of the
   zero fallback (the mis-simulation was the differential
   rejection's root cause).
2. rebuild.rs: a checked result projection never emits a checked
   instruction mid-block (the panic protocol seats the site at the
   terminator, immediately before its cond_branch); the flag
   projection emits the one site, the result resolves to it through
   the value map, and a site whose flag class is a decided non-trap
   constant folds away with its result materializing as the
   unchecked counterpart (block rule
   `checked.result_unchecked`, proven in rule-proofs.md).
3. rebuild.rs: budget degradation remaps a degraded block's
   operands through the function value map (other blocks may have
   redefined their producers), and rebuilt instructions reuse the
   original value ids of the instructions they materialize, so the
   output numbering is stable and a second optimization pass is
   idempotent.
