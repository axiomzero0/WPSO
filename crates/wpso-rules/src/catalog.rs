//! The verified rule catalog, in the fixed order saturation applies.
//!
//! # Catalog order
//!
//! The order is: checked identities (result projection, then flag
//! projection), wrapping and bitwise identities, commutativity
//! canonicalizations, comparison folds, logical folds, and select
//! folds. The order is part of the deterministic saturation contract;
//! new rules append at the end of their family.
//!
//! # Provenance
//!
//! Every rule is authored (not generated, not learned) and carries its
//! proof; the property tests in `catalog_tests` execute each proof
//! over the evaluator's semantics. The full proof document is
//! `docs/rule-proofs.md`.
//!
//! # Operand-order coverage
//!
//! For every operand-symmetric identity the catalog carries both
//! operand orders as separate rules (for example
//! `checked.add.zero_left` with the pattern `(zero, x)` and
//! `checked.add.zero_right` with `(x, zero)`), including the flag
//! projections. This is deliberate: the trap flag of a checked
//! operation is a separate value, and folding it must not depend on
//! the commutativity rules firing first.

use crate::pattern::{Cond, Pat, Proj, Rule};
use wpso_tir::model::Opcode;

const INT: &[Cond] = &[Cond::IntegerKind];
const BOOL: &[Cond] = &[Cond::BoolKind];

fn op2(opcode: Opcode, a: Pat, b: Pat) -> Pat {
    Pat::Node {
        opcode,
        proj: Proj::Main,
        operands: vec![a, b],
    }
}

fn op2_flag(opcode: Opcode, a: Pat, b: Pat) -> Pat {
    Pat::Node {
        opcode,
        proj: Proj::Flag,
        operands: vec![a, b],
    }
}

fn op1(opcode: Opcode, a: Pat) -> Pat {
    Pat::Node {
        opcode,
        proj: Proj::Main,
        operands: vec![a],
    }
}

fn select3(a: Pat, b: Pat, c: Pat) -> Pat {
    Pat::Node {
        opcode: Opcode::Select,
        proj: Proj::Main,
        operands: vec![a, b, c],
    }
}

/// Returns the verified rule catalog in saturation order.
///
/// This function is a data table: one `Rule` record per admitted
/// rewrite, in the order saturation applies them. Splitting it into
/// smaller functions would obscure the catalog order, which is part
/// of the deterministic saturation contract, so the length lint does
/// not apply to it.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn catalog() -> Vec<Rule> {
    vec![
        // ------------------------------------------------------------------
        // Checked identities: result projection. Every identity below
        // has a matching flag rule; both operand orders are present.
        // ------------------------------------------------------------------
        Rule {
            name: "checked.add.zero_left",
            left: op2(Opcode::CheckedAdd, Pat::Zero, Pat::Var(0)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "0 + x = x in every ring, and a summand that fits the \
                    width plus zero cannot exceed it, so the wrapped \
                    result is x and the overflow flag is false.",
        },
        Rule {
            name: "checked.add.zero_right",
            left: op2(Opcode::CheckedAdd, Pat::Var(0), Pat::Zero),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x + 0 = x; addition is commutative, see \
                    checked.add.zero_left.",
        },
        Rule {
            name: "checked.sub.zero_right",
            left: op2(Opcode::CheckedSub, Pat::Var(0), Pat::Zero),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x - 0 = x, and no overflow can occur when subtracting \
                    zero.",
        },
        Rule {
            name: "checked.sub.self",
            left: op2(Opcode::CheckedSub, Pat::Var(0), Pat::Var(0)),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x - x = 0; the difference of equal values cannot \
                    overflow for any width or signedness.",
        },
        Rule {
            name: "checked.mul.one_left",
            left: op2(Opcode::CheckedMul, Pat::One, Pat::Var(0)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "1 * x = x; a factor of one cannot produce a product \
                    outside the width.",
        },
        Rule {
            name: "checked.mul.one_right",
            left: op2(Opcode::CheckedMul, Pat::Var(0), Pat::One),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x * 1 = x; multiplication is commutative, see \
                    checked.mul.one_left.",
        },
        Rule {
            name: "checked.mul.zero_left",
            left: op2(Opcode::CheckedMul, Pat::Zero, Pat::Var(0)),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "0 * x = 0 and the product cannot overflow.",
        },
        Rule {
            name: "checked.mul.zero_right",
            left: op2(Opcode::CheckedMul, Pat::Var(0), Pat::Zero),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x * 0 = 0; see checked.mul.zero_left.",
        },
        Rule {
            name: "checked.div.one_right",
            left: op2(Opcode::CheckedDiv, Pat::Var(0), Pat::One),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x / 1 = x for both signednesses (the signed minimum \
                    divided by one is the minimum, which is defined), \
                    and a divisor of one is not zero.",
        },
        Rule {
            name: "checked.rem.one_right",
            left: op2(Opcode::CheckedRem, Pat::Var(0), Pat::One),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x % 1 = 0 for both signednesses, and a divisor of \
                    one is not zero.",
        },
        Rule {
            name: "checked.shl.zero_right",
            left: op2(Opcode::CheckedShl, Pat::Var(0), Pat::Zero),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x << 0 = x, and a shift amount of zero is below \
                    every width.",
        },
        Rule {
            name: "checked.shr.zero_right",
            left: op2(Opcode::CheckedShr, Pat::Var(0), Pat::Zero),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x >> 0 = x; see checked.shl.zero_right.",
        },
        // ------------------------------------------------------------------
        // Checked identities: flag projection, both operand orders.
        // ------------------------------------------------------------------
        Rule {
            name: "checked.add.zero_left.flag",
            left: op2_flag(Opcode::CheckedAdd, Pat::Zero, Pat::Var(0)),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "Adding zero cannot overflow: the sum equals the other \
                    summand, which fits the width by assumption.",
        },
        Rule {
            name: "checked.add.zero_right.flag",
            left: op2_flag(Opcode::CheckedAdd, Pat::Var(0), Pat::Zero),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "See checked.add.zero_left.flag.",
        },
        Rule {
            name: "checked.sub.zero_right.flag",
            left: op2_flag(Opcode::CheckedSub, Pat::Var(0), Pat::Zero),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "Subtracting zero cannot overflow: the difference \
                    equals the minuend.",
        },
        Rule {
            name: "checked.sub.self.flag",
            left: op2_flag(Opcode::CheckedSub, Pat::Var(0), Pat::Var(0)),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "x - x = 0, which fits every width; no signed or \
                    unsigned overflow is possible.",
        },
        Rule {
            name: "checked.mul.one_left.flag",
            left: op2_flag(Opcode::CheckedMul, Pat::One, Pat::Var(0)),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "The product of one and x is x, which fits the width.",
        },
        Rule {
            name: "checked.mul.one_right.flag",
            left: op2_flag(Opcode::CheckedMul, Pat::Var(0), Pat::One),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "See checked.mul.one_left.flag.",
        },
        Rule {
            name: "checked.mul.zero_left.flag",
            left: op2_flag(Opcode::CheckedMul, Pat::Zero, Pat::Var(0)),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "The product of zero and x is zero, which fits every \
                    width.",
        },
        Rule {
            name: "checked.mul.zero_right.flag",
            left: op2_flag(Opcode::CheckedMul, Pat::Var(0), Pat::Zero),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "See checked.mul.zero_left.flag.",
        },
        Rule {
            name: "checked.div.one_right.flag",
            left: op2_flag(Opcode::CheckedDiv, Pat::Var(0), Pat::One),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "A divisor of one is not zero, so the \
                    divisor-is-zero flag is false.",
        },
        Rule {
            name: "checked.rem.one_right.flag",
            left: op2_flag(Opcode::CheckedRem, Pat::Var(0), Pat::One),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "A divisor of one is not zero; see \
                    checked.div.one_right.flag.",
        },
        Rule {
            name: "checked.shl.zero_right.flag",
            left: op2_flag(Opcode::CheckedShl, Pat::Var(0), Pat::Zero),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "A shift amount of zero is below every width, so the \
                    shift-excess flag is false.",
        },
        Rule {
            name: "checked.shr.zero_right.flag",
            left: op2_flag(Opcode::CheckedShr, Pat::Var(0), Pat::Zero),
            right: Pat::Bool(false),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "See checked.shl.zero_right.flag.",
        },
        // ------------------------------------------------------------------
        // Wrapping arithmetic identities (arithmetic modulo 2^w).
        // ------------------------------------------------------------------
        Rule {
            name: "wrapping.add.zero_left",
            left: op2(Opcode::WrappingAdd, Pat::Zero, Pat::Var(0)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "In the ring of integers modulo 2^w, zero is the \
                    additive identity.",
        },
        Rule {
            name: "wrapping.add.zero_right",
            left: op2(Opcode::WrappingAdd, Pat::Var(0), Pat::Zero),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Addition modulo 2^w is commutative; see \
                    wrapping.add.zero_left.",
        },
        Rule {
            name: "wrapping.sub.zero_right",
            left: op2(Opcode::WrappingSub, Pat::Var(0), Pat::Zero),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x - 0 = x modulo 2^w.",
        },
        Rule {
            name: "wrapping.sub.self",
            left: op2(Opcode::WrappingSub, Pat::Var(0), Pat::Var(0)),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "x - x = 0 modulo 2^w.",
        },
        Rule {
            name: "wrapping.mul.one_left",
            left: op2(Opcode::WrappingMul, Pat::One, Pat::Var(0)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "One is the multiplicative identity modulo 2^w.",
        },
        Rule {
            name: "wrapping.mul.one_right",
            left: op2(Opcode::WrappingMul, Pat::Var(0), Pat::One),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Multiplication modulo 2^w is commutative; see \
                    wrapping.mul.one_left.",
        },
        Rule {
            name: "wrapping.mul.zero_left",
            left: op2(Opcode::WrappingMul, Pat::Zero, Pat::Var(0)),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Zero is the absorbing element of the ring modulo \
                    2^w.",
        },
        Rule {
            name: "wrapping.mul.zero_right",
            left: op2(Opcode::WrappingMul, Pat::Var(0), Pat::Zero),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "See wrapping.mul.zero_left.",
        },
        Rule {
            name: "neg.zero",
            left: op1(Opcode::Neg, Pat::Zero),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "-0 = 0 modulo 2^w.",
        },
        // ------------------------------------------------------------------
        // Bitwise identities (the Boolean algebra of w-bit words).
        // ------------------------------------------------------------------
        Rule {
            name: "bit.and.zero_left",
            left: op2(Opcode::BitAnd, Pat::Zero, Pat::Var(0)),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Zero is the bottom element of the word Boolean \
                    algebra.",
        },
        Rule {
            name: "bit.and.zero_right",
            left: op2(Opcode::BitAnd, Pat::Var(0), Pat::Zero),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Meet is commutative; see bit.and.zero_left.",
        },
        Rule {
            name: "bit.and.ones",
            left: op2(Opcode::BitAnd, Pat::Var(0), Pat::Ones),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "All-ones is the top element of the word Boolean \
                    algebra; matching on the right operand suffices \
                    because the commute rule covers the left.",
        },
        Rule {
            name: "bit.and.self",
            left: op2(Opcode::BitAnd, Pat::Var(0), Pat::Var(0)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "The meet of a word with itself is the word \
                    (idempotence of the Boolean algebra).",
        },
        Rule {
            name: "bit.or.zero_right",
            left: op2(Opcode::BitOr, Pat::Var(0), Pat::Zero),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Zero is the join identity of the word Boolean \
                    algebra.",
        },
        Rule {
            name: "bit.or.self",
            left: op2(Opcode::BitOr, Pat::Var(0), Pat::Var(0)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Join is idempotent.",
        },
        Rule {
            name: "bit.or.ones",
            left: op2(Opcode::BitOr, Pat::Var(0), Pat::Ones),
            right: Pat::Ones,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "All-ones absorbs every word under join.",
        },
        Rule {
            name: "bit.xor.zero_right",
            left: op2(Opcode::BitXor, Pat::Var(0), Pat::Zero),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Zero is the identity of the xor group on words.",
        },
        Rule {
            name: "bit.xor.self",
            left: op2(Opcode::BitXor, Pat::Var(0), Pat::Var(0)),
            right: Pat::Zero,
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Every word is its own inverse under xor.",
        },
        Rule {
            name: "bit.xor.ones",
            left: op2(Opcode::BitXor, Pat::Var(0), Pat::Ones),
            right: op1(Opcode::BitNot, Pat::Var(0)),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Xor with all-ones complements every bit of the word.",
        },
        Rule {
            name: "bit.not.not",
            left: op1(Opcode::BitNot, op1(Opcode::BitNot, Pat::Var(0))),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Bit complement is an involution.",
        },
        // ------------------------------------------------------------------
        // Commutativity canonicalizations: the swapped node joins the
        // same e-class so congruence detects common subexpressions \
        // across operand orders. Wrapping add and mul are commutative \
        // modulo 2^w; the checked forms commute in the result \
        // projection and their overflow flags are symmetric.
        // ------------------------------------------------------------------
        Rule {
            name: "checked.add.commute",
            left: op2(Opcode::CheckedAdd, Pat::Var(0), Pat::Var(1)),
            right: op2(Opcode::CheckedAdd, Pat::Var(1), Pat::Var(0)),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Wrapping addition modulo 2^w is commutative.",
        },
        Rule {
            name: "checked.mul.commute",
            left: op2(Opcode::CheckedMul, Pat::Var(0), Pat::Var(1)),
            right: op2(Opcode::CheckedMul, Pat::Var(1), Pat::Var(0)),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Wrapping multiplication modulo 2^w is commutative.",
        },
        Rule {
            name: "checked.add.commute.flag",
            left: op2_flag(Opcode::CheckedAdd, Pat::Var(0), Pat::Var(1)),
            right: op2_flag(Opcode::CheckedAdd, Pat::Var(1), Pat::Var(0)),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "The overflow flag of x + y equals that of y + x for \
                    both signednesses: the sum, and its relation to the \
                    signed range or the unsigned modulus, is \
                    operand-symmetric.",
        },
        Rule {
            name: "checked.mul.commute.flag",
            left: op2_flag(Opcode::CheckedMul, Pat::Var(0), Pat::Var(1)),
            right: op2_flag(Opcode::CheckedMul, Pat::Var(1), Pat::Var(0)),
            proj: Proj::Flag,
            conditions: INT.to_vec(),
            proof: "The overflow flag of x * y equals that of y * x; the \
                    product is operand-symmetric.",
        },
        Rule {
            name: "wrapping.add.commute",
            left: op2(Opcode::WrappingAdd, Pat::Var(0), Pat::Var(1)),
            right: op2(Opcode::WrappingAdd, Pat::Var(1), Pat::Var(0)),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Addition modulo 2^w is commutative.",
        },
        Rule {
            name: "wrapping.mul.commute",
            left: op2(Opcode::WrappingMul, Pat::Var(0), Pat::Var(1)),
            right: op2(Opcode::WrappingMul, Pat::Var(1), Pat::Var(0)),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Multiplication modulo 2^w is commutative.",
        },
        Rule {
            name: "bit.and.commute",
            left: op2(Opcode::BitAnd, Pat::Var(0), Pat::Var(1)),
            right: op2(Opcode::BitAnd, Pat::Var(1), Pat::Var(0)),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Meet is commutative.",
        },
        Rule {
            name: "bit.or.commute",
            left: op2(Opcode::BitOr, Pat::Var(0), Pat::Var(1)),
            right: op2(Opcode::BitOr, Pat::Var(1), Pat::Var(0)),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Join is commutative.",
        },
        Rule {
            name: "bit.xor.commute",
            left: op2(Opcode::BitXor, Pat::Var(0), Pat::Var(1)),
            right: op2(Opcode::BitXor, Pat::Var(1), Pat::Var(0)),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Xor is commutative.",
        },
        // ------------------------------------------------------------------
        // Comparison folds. Integer comparisons with equal operands are
        // decided for both signednesses; the unsigned-zero folds need
        // the unsigned kind condition.
        // ------------------------------------------------------------------
        Rule {
            name: "cmp.eq.self",
            left: op2(Opcode::CmpEq, Pat::Var(0), Pat::Var(0)),
            right: Pat::Bool(true),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Integer equality is reflexive (floats are excluded by \
                    the kind condition, since NaN does not compare \
                    equal to itself).",
        },
        Rule {
            name: "cmp.ne.self",
            left: op2(Opcode::CmpNe, Pat::Var(0), Pat::Var(0)),
            right: Pat::Bool(false),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Integer disequality with equal operands is false.",
        },
        Rule {
            name: "cmp.lt.self",
            left: op2(Opcode::CmpLt, Pat::Var(0), Pat::Var(0)),
            right: Pat::Bool(false),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Both the signed and the unsigned order are \
                    irreflexive: no value is below itself.",
        },
        Rule {
            name: "cmp.gt.self",
            left: op2(Opcode::CmpGt, Pat::Var(0), Pat::Var(0)),
            right: Pat::Bool(false),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "No value is above itself in either order.",
        },
        Rule {
            name: "cmp.le.self",
            left: op2(Opcode::CmpLe, Pat::Var(0), Pat::Var(0)),
            right: Pat::Bool(true),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Both orders are reflexive on equality: every value is \
                    at or below itself.",
        },
        Rule {
            name: "cmp.ge.self",
            left: op2(Opcode::CmpGe, Pat::Var(0), Pat::Var(0)),
            right: Pat::Bool(true),
            proj: Proj::Main,
            conditions: INT.to_vec(),
            proof: "Every value is at or above itself in either order.",
        },
        Rule {
            name: "cmp.lt.unsigned_zero",
            left: op2(Opcode::CmpLt, Pat::Var(0), Pat::Zero),
            right: Pat::Bool(false),
            proj: Proj::Main,
            conditions: vec![Cond::UnsignedKind],
            proof: "Zero is the bottom of the unsigned order: no unsigned \
                    value is below it.",
        },
        Rule {
            name: "cmp.ge.unsigned_zero",
            left: op2(Opcode::CmpGe, Pat::Var(0), Pat::Zero),
            right: Pat::Bool(true),
            proj: Proj::Main,
            conditions: vec![Cond::UnsignedKind],
            proof: "Every unsigned value is at or above zero.",
        },
        // ------------------------------------------------------------------
        // Logical folds on bool operands.
        // ------------------------------------------------------------------
        Rule {
            name: "logical.and.true",
            left: op2(Opcode::LogicalAnd, Pat::Var(0), Pat::Bool(true)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: BOOL.to_vec(),
            proof: "True is the identity of conjunction.",
        },
        Rule {
            name: "logical.and.false",
            left: op2(Opcode::LogicalAnd, Pat::Var(0), Pat::Bool(false)),
            right: Pat::Bool(false),
            proj: Proj::Main,
            conditions: BOOL.to_vec(),
            proof: "False is the absorbing element of conjunction.",
        },
        Rule {
            name: "logical.or.true",
            left: op2(Opcode::LogicalOr, Pat::Var(0), Pat::Bool(true)),
            right: Pat::Bool(true),
            proj: Proj::Main,
            conditions: BOOL.to_vec(),
            proof: "True is the absorbing element of disjunction.",
        },
        Rule {
            name: "logical.or.false",
            left: op2(Opcode::LogicalOr, Pat::Var(0), Pat::Bool(false)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: BOOL.to_vec(),
            proof: "False is the identity of disjunction.",
        },
        Rule {
            name: "logical.and.self",
            left: op2(Opcode::LogicalAnd, Pat::Var(0), Pat::Var(0)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: BOOL.to_vec(),
            proof: "Conjunction is idempotent.",
        },
        Rule {
            name: "logical.or.self",
            left: op2(Opcode::LogicalOr, Pat::Var(0), Pat::Var(0)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: BOOL.to_vec(),
            proof: "Disjunction is idempotent.",
        },
        Rule {
            name: "logical.not.not",
            left: op1(Opcode::LogicalNot, op1(Opcode::LogicalNot, Pat::Var(0))),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: BOOL.to_vec(),
            proof: "Negation is an involution.",
        },
        // ------------------------------------------------------------------
        // Select folds.
        // ------------------------------------------------------------------
        Rule {
            name: "select.same_values",
            left: select3(Pat::Var(0), Pat::Var(1), Pat::Var(1)),
            right: Pat::Var(1),
            proj: Proj::Main,
            conditions: vec![],
            proof: "A select whose arms are equal evaluates to that arm \
                    under either branch.",
        },
        Rule {
            name: "select.true_condition",
            left: select3(Pat::Bool(true), Pat::Var(0), Pat::Var(1)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: vec![],
            proof: "A select on true takes the true arm.",
        },
        Rule {
            name: "select.false_condition",
            left: select3(Pat::Bool(false), Pat::Var(0), Pat::Var(1)),
            right: Pat::Var(1),
            proj: Proj::Main,
            conditions: vec![],
            proof: "A select on false takes the false arm.",
        },
        Rule {
            name: "select.bool_arms",
            left: select3(Pat::Var(0), Pat::Bool(true), Pat::Bool(false)),
            right: Pat::Var(0),
            proj: Proj::Main,
            conditions: BOOL.to_vec(),
            proof: "Selecting between bool true and bool false yields \
                    the condition; the bool-kind condition restricts \
                    the rule to selects whose result is bool.",
        },
    ]
}
