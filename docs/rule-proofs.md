# Rule proofs

Every rule in crates/wpso-rules/src/catalog.rs carries a proof
statement. Four families:

1. Ring identities (wrapping arithmetic is arithmetic modulo 2^w):
   0 additive identity, 1 multiplicative identity, 0 absorbing,
   x - x = 0, commutativity of add/mul, neg(0) = 0.
2. Boolean algebra identities on w-bit words: meet/join identities,
   absorption, idempotence, xor identities (0 identity, self-inverse,
   all-ones = complement), bit_not involution.
3. Checked-operation identities, result and flag projections, both
   operand orders: x+0, x-0, x-x, x*1, x*0, x/1, x%1, x<<0, x>>0 all
   have provably false trap flags and stated wrapped results; the
   overflow conditions of x+y and x*y are operand-symmetric, so the
   checked commute rules hold in both projections.
4. Comparison/logical/select identities: equal-operand folds for
   integers (floats excluded because of NaN), unsigned-below-zero
   folds, boolean identities, select folds.

Block-level rule control.cond_branch_constant: a decided constant
condition makes branching to its taken edge equivalent for every
execution.

Mechanical execution: catalog_tests.rs evaluates every rule's two
trees over the evaluator's semantics, exhaustively for 8-bit kinds
and over boundary-plus-deterministic sets for wider kinds.
