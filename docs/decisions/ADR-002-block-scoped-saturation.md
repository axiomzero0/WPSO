# ADR-002: Block-scoped equality saturation first

Design section 13.2 stages the hierarchy. Levels 1-2 are implemented:
one e-graph per basic block, pinned instructions in order, pure
dataflow rewritten, live-out values materialized before the
terminator. Loop and function levels are declared in the stub
inventory. Soundness argument stays small: per-block total
equivalence of pure computations with pinned order preserved.
