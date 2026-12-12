//! The rule pattern language and the evaluation harness used by the
//! property tests.
//!
//! # How It Works
//!
//! A [`Pat`] is a tree: variables (bound to e-classes at match time),
//! kind-relative integer constants, boolean constants, and operation
//! nodes carrying their opcode, projection, and operand patterns.
//! [`eval_pat`] interprets a tree over concrete operand bit patterns
//! through [`wpso_core::semantics`], returning `None` outside the
//! defined domain. A [`Rule`] pairs a left pattern (what to match)
//! with a right pattern (what it is equivalent to), records which
//! projection the pair talks about, and carries side conditions and
//! the proof statement.

use wpso_tir::model::{Opcode, TypeKind};

/// The projection of a checked operation a pattern refers to: the
/// wrapped result or the trap flag. Non-checked operations use
/// [`Proj::Main`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Proj {
    /// The wrapped result of the operation.
    Main,
    /// The trap flag of a `checked_*` operation.
    Flag,
}

/// One side condition of a rule, evaluated against the matched node's
/// type kind.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Cond {
    /// The kind must be an integer scalar (any width, either
    /// signedness). All arithmetic and bitwise rules carry it.
    IntegerKind,
    /// The kind must be an unsigned integer scalar.
    UnsignedKind,
    /// The kind must be bool. Logical opcodes operate on bool
    /// operands, and their identities hold for bool values.
    BoolKind,
}

impl Cond {
    /// Whether a kind satisfies the condition.
    #[must_use]
    pub const fn holds(self, kind: TypeKind) -> bool {
        match self {
            Self::IntegerKind => kind.is_integer(),
            Self::UnsignedKind => kind.is_integer() && !kind.is_signed_integer(),
            Self::BoolKind => matches!(kind, TypeKind::Bool),
        }
    }
}

/// A pattern tree.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Pat {
    /// A variable bound at match time; the index is local to the rule.
    Var(u8),
    /// The constant 0 of the enclosing node's kind.
    Zero,
    /// The constant 1 of the enclosing node's kind.
    One,
    /// The all-ones constant of the enclosing node's kind (-1 for
    /// signed kinds).
    Ones,
    /// A boolean constant.
    Bool(bool),
    /// An operation node: opcode, projection, operands.
    Node {
        opcode: Opcode,
        proj: Proj,
        operands: Vec<Pat>,
    },
}

/// The stable identifier of an admitted rule.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct RuleId(pub u32);

/// A verified rewrite rule.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Rule {
    /// Stable dotted identifier, unique in the catalog.
    pub name: &'static str,
    /// The pattern that is matched against an e-node.
    pub left: Pat,
    /// The equivalent pattern the match proves.
    pub right: Pat,
    /// Which projection of the matched node the rule produces.
    pub proj: Proj,
    /// Side conditions on the matched node's kind.
    pub conditions: Vec<Cond>,
    /// The proof statement: why the two trees are equal for every
    /// input in the rule's domain.
    pub proof: &'static str,
}

impl Rule {
    /// Whether the rule's conditions hold for `kind`.
    #[must_use]
    pub fn kind_applies(&self, kind: TypeKind) -> bool {
        self.conditions.iter().all(|cond| cond.holds(kind))
    }
}

/// The value a pattern evaluates to: result bits, and the trap flag
/// when the pattern's root is a flag projection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PatValue {
    /// The result bits, masked to the kind's width.
    pub result: u64,
    /// The trap flag when the root is [`Proj::Flag`].
    pub flag: Option<bool>,
}

/// Evaluates a pattern over concrete variable bits.
///
/// `vars` maps variable indices to operand bit patterns; `kind` is the
/// kind of the rule's enclosing node, which fixes the width and the
/// kind-relative constants. Returns `None` when any node evaluates
/// outside the defined domain (see the semantics module).
///
/// # Panics
///
/// Panics when a variable index is missing from `vars`; the harness
/// binds every variable of the left pattern before evaluation.
#[must_use]
pub fn eval_pat(pat: &Pat, kind: TypeKind, vars: &[u64]) -> Option<PatValue> {
    match pat {
        Pat::Var(index) => Some(PatValue {
            result: vars[usize::from(*index)],
            flag: None,
        }),
        Pat::Zero => Some(PatValue {
            result: 0,
            flag: None,
        }),
        Pat::One => Some(PatValue {
            result: 1,
            flag: None,
        }),
        Pat::Ones => Some(PatValue {
            result: wpso_core::semantics::mask(wpso_core::semantics::bit_width(kind)),
            flag: None,
        }),
        Pat::Bool(value) => Some(PatValue {
            result: u64::from(*value),
            flag: None,
        }),
        Pat::Node {
            opcode,
            proj,
            operands,
        } => {
            let mut bits = [0u64; 3];
            if operands.len() > bits.len() {
                // No rule has more than three operands; the pattern
                // language is closed over the pure opcodes.
                return None;
            }
            for (index, operand) in operands.iter().enumerate() {
                bits[index] = eval_pat(operand, kind, vars)?.result;
            }
            if *proj == Proj::Flag {
                if !matches!(
                    *opcode,
                    Opcode::CheckedAdd
                        | Opcode::CheckedSub
                        | Opcode::CheckedMul
                        | Opcode::CheckedDiv
                        | Opcode::CheckedRem
                        | Opcode::CheckedShl
                        | Opcode::CheckedShr
                ) {
                    // Flag projections exist only on checked operations.
                    return None;
                }
                let outcome = wpso_core::semantics::eval(*opcode, kind, bits[0], bits[1])?;
                // A flag projection's value is the flag itself, as a
                // bool bit pattern.
                let flag = outcome.flag?;
                return Some(PatValue {
                    result: u64::from(flag),
                    flag: Some(flag),
                });
            }
            if *opcode == Opcode::Select {
                // Select is total: the condition is a bool bit
                // pattern, and the selected operand passes through.
                let selected = if bits[0] & 1 == 1 { bits[1] } else { bits[2] };
                return Some(PatValue {
                    result: selected,
                    flag: None,
                });
            }
            let outcome = wpso_core::semantics::eval(*opcode, kind, bits[0], bits[1])?;
            Some(PatValue {
                result: outcome.result,
                flag: outcome.flag,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_select_kinds() {
        assert!(Cond::IntegerKind.holds(TypeKind::U32));
        assert!(Cond::IntegerKind.holds(TypeKind::I8));
        assert!(!Cond::IntegerKind.holds(TypeKind::F32));
        assert!(Cond::UnsignedKind.holds(TypeKind::U8));
        assert!(!Cond::UnsignedKind.holds(TypeKind::I8));
    }

    #[test]
    fn eval_pat_interprets_trees() {
        // (x + 0) with x = 7, kind u8.
        let tree = Pat::Node {
            opcode: Opcode::WrappingAdd,
            proj: Proj::Main,
            operands: vec![Pat::Var(0), Pat::Zero],
        };
        let value = eval_pat(&tree, TypeKind::U8, &[7]).expect("total");
        assert_eq!(value.result, 7);
    }
}
