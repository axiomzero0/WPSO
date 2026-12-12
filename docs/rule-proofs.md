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

Block-level rule checked.result_unchecked: the evaluator defines a
checked operation's result as the wrapped arithmetic result and its
trap as the flag, so whenever saturation decides the flag is the
non-trap constant, the result projection equals the unchecked
counterpart's result (checked add/sub/mul to wrapping add/sub/mul,
checked shl/shr to wrapping shl/shr). Checked div and rem have no
counterpart — TIR's plain div and rem are the trapping forms — so
their result projections fail closed instead. The rule fires only
when the panic-protocol site is absent (the terminator folded), so
no trap behavior is dropped; the oracle test
`checked_result_matches_unchecked_when_non_trapping` (rebuild.rs)
checks the equation exhaustively over 8-bit operands, skipping only
the operand pairs whose flags decide to trap.

Mechanical execution: catalog_tests.rs evaluates every rule's two
trees over the evaluator's semantics, exhaustively for 8-bit kinds
and over boundary-plus-deterministic sets for wider kinds.
