# Stub inventory and implementation status

| Component | Status |
| --- | --- |
| TIR adapter | Implemented (19 tests) |
| Evaluator / semantic profile | Implemented (exhaustive 8-bit oracle tests) |
| Rule catalog | Implemented (72 rules, per-rule property tests) |
| Block e-graphs, saturation, extraction, rebuild | Implemented |
| Acceptance gate | Implemented; one open defect below |
| Bridge dump tool | Implemented (g++ 14+, tether checkout) |
| Loop-level e-graphs (design stage 5) | Planned |
| Interprocedural search (stage 5) | Planned |
| Machine-level superoptimization (stage 7) | Planned (delegated to LLVM per the tether backend boundary) |
| Heterogeneous partitioning (stage 8) | Planned |
| Distributed/incremental (stage 9) | Planned |
| Float and cast rewrite rules | Planned (congruence merging only) |
| 5-review iteration cycle | Not run; declared as the immediate next step |

## Known open defect

Five wpso-opt integration tests fail: the differential gate rejects
rebuilt modules on blocks where a folded checked site feeds a
cond_branch (panic-protocol pair bookkeeping after the fold). All
unit suites pass (wpso-tir 19, wpso-core 23, wpso-rules 7, wpso-opt
lib 5 = 54 green); the CLI is fail-closed on gate rejection (the
baseline is written and a nonzero exit returned), so the failure mode
is a rejected candidate, never an unvalidated artifact. The fix is
localized to rebuild.rs emission before a folded terminator and
gate.rs folded-pair bookkeeping.
