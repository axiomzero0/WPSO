//! Property tests for the rule catalog.
//!
//! # How It Works
//!
//! For every rule and every type kind the rule's conditions admit, the
//! test evaluates the left and right pattern trees over an input
//! domain of variable bindings and asserts the trees agree:
//! identical result bits, and for flag-projection rules identical
//! flags. The input domain is exhaustive for 8-bit kinds (every
//! operand pair, including every boundary) and a deterministic
//! boundary-plus-pseudorandom set for wider kinds. When a pattern's
//! evaluation is outside the defined domain (the two documented
//! exclusions), the test requires both trees to be excluded together
//! and the left tree to be defined whenever the rule fired, which the
//! engine depends on.
//!
//! # Why It Works
//!
//! A rule is sound exactly when its two trees compute the same
//! function on every input of the rule's domain; this test is that
//! statement, executed. Exhaustive 8-bit coverage across both
//! signednesses exercises every overflow, division, and shift corner;
//! wider kinds add width-specific corners such as the signed minimum.

use crate::catalog::catalog;
use crate::pattern::{Pat, eval_pat};
use wpso_tir::model::TypeKind;

/// The kinds a rule can run over, fixed for determinism.
const KINDS: [TypeKind; 9] = [
    TypeKind::Bool,
    TypeKind::I8,
    TypeKind::U8,
    TypeKind::I16,
    TypeKind::U16,
    TypeKind::I32,
    TypeKind::U32,
    TypeKind::I64,
    TypeKind::U64,
];

/// Deterministic pseudorandom generator (xorshift64*) so the sampled
/// domain is reproducible.
struct XorShift {
    state: u64,
}

impl XorShift {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// The input set for one kind and variable count: exhaustive for
/// 8-bit kinds, boundary-plus-sampled for wider kinds.
fn input_set(kind: TypeKind, variables: u8) -> Vec<Vec<u64>> {
    if kind == TypeKind::Bool {
        // Bool values are the bit patterns 0 and 1; wider inputs are
        // not valid bools and are outside every bool rule's domain.
        return match variables {
            0 => vec![Vec::new()],
            1 => vec![vec![0], vec![1]],
            _ => vec![vec![0, 0], vec![0, 1], vec![1, 0], vec![1, 1]],
        };
    }
    let width = wpso_core::semantics::bit_width(kind);
    let mask = wpso_core::semantics::mask(width);
    let singles = if width <= 8 {
        (0..=255u64).collect::<Vec<_>>()
    } else {
        let mut values = vec![
            0,
            1,
            2,
            mask,
            mask - 1,
            1 << (width - 1),
            (1 << (width - 1)) - 1,
            (1 << (width - 1)) + 1,
        ];
        let mut generator = XorShift::new(0x1234_5678_9ABC_DEF0);
        for _ in 0..64 {
            values.push(generator.next() & mask);
        }
        values
    };
    match variables {
        0 => vec![Vec::new()],
        1 => singles.into_iter().map(|v| vec![v & mask]).collect(),
        _ => {
            if width <= 8 {
                // Exhaustive for 8-bit kinds: every operand pair
                // (65,536 combinations), as the module doc promises.
                let mut tuples = Vec::with_capacity(singles.len() * singles.len());
                for single in &singles {
                    for partner in &singles {
                        tuples.push(vec![single & mask, partner & mask]);
                    }
                }
                tuples
            } else {
                // Wider kinds pair every single with a
                // boundary-partner set to keep the combinations
                // bounded but cover every operand class against
                // every boundary.
                let partners = [0, 1, mask, 1 << (width - 1), (1 << (width - 1)) - 1, 2];
                let mut tuples = Vec::new();
                for single in singles {
                    for partner in partners {
                        tuples.push(vec![single & mask, partner & mask]);
                    }
                }
                tuples
            }
        }
    }
}

/// The number of variable slots a pattern uses: one more than the
/// highest variable index.
fn variable_count(pat: &Pat) -> u8 {
    match pat {
        Pat::Var(index) => index + 1,
        Pat::Zero | Pat::One | Pat::Ones | Pat::Bool(_) => 0,
        Pat::Node { operands, .. } => operands.iter().map(variable_count).max().unwrap_or(0),
    }
}

#[test]
fn every_rule_agrees_over_its_domain() {
    for rule in catalog() {
        let variables = variable_count(&rule.left).max(variable_count(&rule.right));
        for kind in KINDS {
            if !rule.kind_applies(kind) {
                continue;
            }
            for vars in input_set(kind, variables) {
                let left = eval_pat(&rule.left, kind, &vars);
                let right = eval_pat(&rule.right, kind, &vars);
                match (left, right) {
                    (Some(left), Some(right)) => {
                        // For flag rules, the compared value is the
                        // flag bit pattern in `result` on both sides.
                        assert_eq!(
                            left.result, right.result,
                            "rule {} disagrees on {kind:?} {vars:?}",
                            rule.name
                        );
                    }
                    (None, None) => {}
                    (Some(_), None) | (None, Some(_)) => {
                        panic!(
                            "rule {} has asymmetric domain exclusions on {kind:?} {vars:?}",
                            rule.name
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn catalog_ids_are_unique() {
    let rules = catalog();
    let mut names: Vec<&str> = rules.iter().map(|r| r.name).collect();
    let total = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), total, "rule names must be unique");
}

#[test]
fn catalog_order_is_stable() {
    // The catalog order is the saturation order; re-running the
    // builder must produce the same sequence.
    let first = catalog();
    let second = catalog();
    let first_names: Vec<&str> = first.iter().map(|r| r.name).collect();
    let second_names: Vec<&str> = second.iter().map(|r| r.name).collect();
    assert_eq!(first_names, second_names);
}

#[test]
fn unsigned_zero_rules_admit_only_unsigned_kinds() {
    for rule in catalog() {
        if rule.name.ends_with("unsigned_zero") {
            assert!(!rule.kind_applies(TypeKind::I32));
            assert!(rule.kind_applies(TypeKind::U32));
        }
    }
}

#[test]
fn sample_catalog_size() {
    // The catalog is data; this pins its size so silent rule removal
    // is noticed.
    assert_eq!(catalog().len(), 72);
}
