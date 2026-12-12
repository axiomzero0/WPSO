//! The Tether 0.1 pure-operation evaluator: the semantic profile of
//! every opcode the optimizer may rewrite.
//!
//! # How It Works
//!
//! [`eval`] maps one pure operation, its type kind, its bit width, and
//! its operand bit patterns to the operation's result bits and, for
//! `checked_*` operations, the trap flag. Inputs and results are raw
//! `u64` bit patterns truncated to the operation's width, matching the
//! in-memory representation of TIR constants and the backend contract
//! of `tether-compiler/include/tether/ir/tir.hpp`.
//!
//! # Why It Works
//!
//! Each opcode's semantics are the documented backend lowering:
//! `checked_add`, `checked_sub`, and `checked_mul` are the LLVM
//! `*_with_overflow` intrinsics (wrapped result plus overflow flag,
//! signedness from the operand type); `checked_div` and `checked_rem`
//! are `(s|u)div`/`(s|u)rem` with the divisor-is-zero flag;
//! `checked_shl` and `checked_shr` are `shl`/`(a|l)shr` with the
//! shift-excess flag; comparisons take their signedness from the left
//! operand's type; `wrapping_*` and the plain float opcodes carry no
//! flag. Operations outside the defined domain evaluate to `None`:
//! a wrapping or plain shift whose amount reaches the bit width is
//! poison in the backend contract, and signed division of the minimum
//! by minus one is undefined there; the optimizer must not reason
//! about such combinations, so the evaluator refuses them.
//!
//! # Errors
//!
//! `None` from [`eval`] is a domain exclusion, not an error to report:
//! callers treat it as "not evaluable", and no rewrite may depend on
//! the value of an excluded combination.
//!
//! # Performance
//!
//! O(1) per evaluation with no allocation. The evaluator is the hot
//! core of constant folding during saturation, so its arithmetic uses
//! widening (`u128`) only where overflow detection needs it.

// This module is a bit-level evaluator: integer casts between u64,
// u128, i64, and u32 are deliberate reinterpretations of bit patterns
// (masked to the operation's width), which is the module's purpose.
// The sign-loss, truncation, and wrap lints therefore do not apply.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]

use wpso_tir::model::{Opcode, TypeKind};

/// The result of one pure evaluation: the result bits and, for
/// `checked_*` operations, the trap flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EvalOutcome {
    /// The result bits, truncated to the operation's width.
    pub result: u64,
    /// The trap flag of a `checked_*` operation.
    pub flag: Option<bool>,
}

/// Whether [`bit_width`] is defined for the kind. The evaluator
/// declines the kinds without a bit width (returns `None`) instead of
/// panicking: valid modules can carry casts and comparisons over
/// composite operands (the structural verifier checks only operand
/// agreement), and failing closed beats crashing the job. The
/// pointer-like and enum kinds do have widths and compare as raw bit
/// patterns.
#[must_use]
pub fn has_bit_width(kind: TypeKind) -> bool {
    !matches!(
        kind,
        TypeKind::Unit | TypeKind::Never | TypeKind::Array | TypeKind::Struct | TypeKind::Union
    )
}

/// The bit width of a type kind under the LP64 layout model.
///
/// # Panics
///
/// Panics for kinds without a bit width (see [`has_bit_width`]);
/// callers that consume untrusted kinds must check first, as
/// [`eval`] does.
#[must_use]
pub fn bit_width(kind: TypeKind) -> u32 {
    match kind {
        TypeKind::Bool | TypeKind::I8 | TypeKind::U8 => 8,
        TypeKind::I16 | TypeKind::U16 => 16,
        TypeKind::Char | TypeKind::I32 | TypeKind::U32 | TypeKind::F32 | TypeKind::Enum => 32,
        TypeKind::I64
        | TypeKind::U64
        | TypeKind::F64
        | TypeKind::ISize
        | TypeKind::USize
        | TypeKind::RefShared
        | TypeKind::RefMut
        | TypeKind::RawPtr
        | TypeKind::Slice
        | TypeKind::FnPtr
        | TypeKind::TraitObject => 64,
        _ => panic!("bit width is defined for scalar kinds only, got {kind:?}"),
    }
}

/// Masks a bit pattern to the given width.
#[must_use]
pub fn mask(width: u32) -> u64 {
    if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    }
}

/// Sign-extends the low `width` bits of `bits` to a full i64.
#[must_use]
fn sign_extend(bits: u64, width: u32) -> i64 {
    let shift = 64 - width;
    ((bits << shift) as i64) >> shift
}

/// Evaluates one pure integer operation. `kind` is the operand type
/// kind, which fixes the width and signedness of both operands and the
/// result.
///
/// Returns `None` for operand combinations outside the defined
/// domain, as documented in the module header, and for kinds
/// without a bit width (see [`has_bit_width`]).
#[must_use]
pub fn eval(opcode: Opcode, kind: TypeKind, lhs: u64, rhs: u64) -> Option<EvalOutcome> {
    if !has_bit_width(kind) {
        return None;
    }
    let width = bit_width(kind);
    let a = lhs & mask(width);
    let b = rhs & mask(width);
    let signed = kind.is_signed_integer();
    match opcode {
        Opcode::CheckedAdd => Some(eval_checked_add(signed, width, a, b)),
        Opcode::CheckedSub => Some(eval_checked_sub(signed, width, a, b)),
        Opcode::CheckedMul => Some(eval_checked_mul(signed, width, a, b)),
        Opcode::CheckedDiv => eval_checked_div(signed, width, a, b),
        Opcode::CheckedRem => eval_checked_rem(signed, width, a, b),
        Opcode::CheckedShl | Opcode::CheckedShr | Opcode::WrappingShl | Opcode::WrappingShr => {
            eval_shift(opcode, signed, width, a, b)
        }
        Opcode::WrappingAdd
        | Opcode::WrappingSub
        | Opcode::WrappingMul
        | Opcode::ShiftLeft
        | Opcode::ShiftRight
        | Opcode::BitAnd
        | Opcode::BitOr
        | Opcode::BitXor
        | Opcode::Neg => eval_wrapping_and_plain(opcode, signed, width, a, b),
        Opcode::CmpEq
        | Opcode::CmpNe
        | Opcode::CmpLt
        | Opcode::CmpLe
        | Opcode::CmpGt
        | Opcode::CmpGe => Some(eval_compare(opcode, signed, width, a, b)),
        Opcode::LogicalAnd | Opcode::LogicalOr | Opcode::LogicalNot | Opcode::BitNot => {
            Some(eval_logical(opcode, width, a, b))
        }
        _ => None,
    }
}

/// Checked add: wrapped result plus overflow flag per signedness.
fn eval_checked_add(signed: bool, width: u32, a: u64, b: u64) -> EvalOutcome {
    let (wrapped, overflow) = if signed {
        let sum = i128::from(sign_extend(a, width)) + i128::from(sign_extend(b, width));
        let range = signed_range(width);
        (wrap_i128(sum, width), sum < range.0 || sum > range.1)
    } else {
        let sum = u128::from(a) + u128::from(b);
        (sum as u64, sum > u128::from(mask(width)))
    };
    EvalOutcome {
        result: wrapped & mask(width),
        flag: Some(overflow),
    }
}

/// Checked subtract: wrapped result plus overflow flag per signedness.
fn eval_checked_sub(signed: bool, width: u32, a: u64, b: u64) -> EvalOutcome {
    let (wrapped, overflow) = if signed {
        let difference = i128::from(sign_extend(a, width)) - i128::from(sign_extend(b, width));
        let range = signed_range(width);
        (
            wrap_i128(difference, width),
            difference < range.0 || difference > range.1,
        )
    } else {
        (a.wrapping_sub(b), a < b)
    };
    EvalOutcome {
        result: wrapped & mask(width),
        flag: Some(overflow),
    }
}

/// Checked multiply: wrapped result plus overflow flag per signedness.
fn eval_checked_mul(signed: bool, width: u32, a: u64, b: u64) -> EvalOutcome {
    let (wrapped, overflow) = if signed {
        let product = i128::from(sign_extend(a, width)) * i128::from(sign_extend(b, width));
        let range = signed_range(width);
        (
            wrap_i128(product, width),
            product < range.0 || product > range.1,
        )
    } else {
        let product = u128::from(a) * u128::from(b);
        (product as u64, product > u128::from(mask(width)))
    };
    EvalOutcome {
        result: wrapped & mask(width),
        flag: Some(overflow),
    }
}

/// Checked division: quotient plus divisor-is-zero flag. Signed
/// minimum by minus one is excluded from the domain.
fn eval_checked_div(signed: bool, width: u32, a: u64, b: u64) -> Option<EvalOutcome> {
    if b == 0 {
        // The trap flag is the divisor-is-zero signal; the result
        // bits are irrelevant on the trap path.
        return Some(EvalOutcome {
            result: 0,
            flag: Some(true),
        });
    }
    if signed && sign_extend(a, width) == min_value(width) && b == mask(width) {
        // Signed minimum divided by minus one: undefined in the
        // backend contract.
        return None;
    }
    let quotient = if signed {
        (sign_extend(a, width) / sign_extend(b, width)) as u64 & mask(width)
    } else {
        a / b
    };
    Some(EvalOutcome {
        result: quotient,
        flag: Some(false),
    })
}

/// Checked remainder: remainder plus divisor-is-zero flag. Signed
/// minimum by minus one is excluded from the domain.
fn eval_checked_rem(signed: bool, width: u32, a: u64, b: u64) -> Option<EvalOutcome> {
    if b == 0 {
        return Some(EvalOutcome {
            result: 0,
            flag: Some(true),
        });
    }
    if signed && sign_extend(a, width) == min_value(width) && b == mask(width) {
        return None;
    }
    let remainder = if signed {
        (sign_extend(a, width) % sign_extend(b, width)) as u64 & mask(width)
    } else {
        a % b
    };
    Some(EvalOutcome {
        result: remainder,
        flag: Some(false),
    })
}

/// Shift family: checked shifts report excess through the flag; plain
/// and wrapping shifts with an excessive amount are poison and
/// evaluate to `None`.
fn eval_shift(opcode: Opcode, signed: bool, width: u32, a: u64, b: u64) -> Option<EvalOutcome> {
    let excess = b >= u64::from(width);
    let shift = if excess { 0 } else { b as u32 };
    let is_shr = matches!(opcode, Opcode::CheckedShr | Opcode::WrappingShr);
    if excess && matches!(opcode, Opcode::WrappingShl | Opcode::WrappingShr) {
        // Plain shifts past the width are poison in the backend
        // contract; the checked forms report the excess through the
        // flag instead.
        return None;
    }
    let result = if is_shr {
        if signed {
            ((sign_extend(a, width) >> shift) as u64) & mask(width)
        } else {
            (a >> shift) & mask(width)
        }
    } else {
        (a << shift) & mask(width)
    };
    Some(EvalOutcome {
        result,
        flag: matches!(opcode, Opcode::CheckedShl | Opcode::CheckedShr).then_some(excess),
    })
}

/// Wrapping arithmetic, plain shifts, bitwise, and negation. Plain
/// shifts with an excessive amount evaluate to `None`.
fn eval_wrapping_and_plain(
    opcode: Opcode,
    signed: bool,
    width: u32,
    a: u64,
    b: u64,
) -> Option<EvalOutcome> {
    let result = match opcode {
        Opcode::WrappingAdd => a.wrapping_add(b) & mask(width),
        Opcode::WrappingSub => a.wrapping_sub(b) & mask(width),
        Opcode::WrappingMul => a.wrapping_mul(b) & mask(width),
        Opcode::BitAnd => a & b,
        Opcode::BitOr => a | b,
        Opcode::BitXor => a ^ b,
        Opcode::Neg => a.wrapping_neg() & mask(width),
        Opcode::ShiftLeft | Opcode::ShiftRight => {
            if b >= u64::from(width) {
                return None;
            }
            if opcode == Opcode::ShiftLeft {
                (a << b) & mask(width)
            } else if signed {
                ((sign_extend(a, width) >> b as u32) as u64) & mask(width)
            } else {
                (a >> b as u32) & mask(width)
            }
        }
        _ => unreachable!("wrapping family covers these opcodes"),
    };
    Some(EvalOutcome { result, flag: None })
}

/// Comparisons, with signedness from the operand type.
fn eval_compare(opcode: Opcode, signed: bool, width: u32, a: u64, b: u64) -> EvalOutcome {
    let compare = |order: std::cmp::Ordering| -> u64 {
        match opcode {
            Opcode::CmpEq => u64::from(order == std::cmp::Ordering::Equal),
            Opcode::CmpNe => u64::from(order != std::cmp::Ordering::Equal),
            Opcode::CmpLt => u64::from(order == std::cmp::Ordering::Less),
            Opcode::CmpLe => u64::from(order != std::cmp::Ordering::Greater),
            Opcode::CmpGt => u64::from(order == std::cmp::Ordering::Greater),
            Opcode::CmpGe => u64::from(order != std::cmp::Ordering::Less),
            _ => unreachable!("compare family covers these opcodes"),
        }
    };
    let order = if signed {
        sign_extend(a, width).cmp(&sign_extend(b, width))
    } else {
        a.cmp(&b)
    };
    EvalOutcome {
        result: compare(order),
        flag: None,
    }
}

/// Logical operations on bool operands and bitwise not.
fn eval_logical(opcode: Opcode, width: u32, a: u64, b: u64) -> EvalOutcome {
    let result = match opcode {
        Opcode::LogicalAnd => u64::from(a & b != 0),
        Opcode::LogicalOr => u64::from(a | b != 0),
        Opcode::LogicalNot => u64::from(a & 1 == 0),
        Opcode::BitNot => (!a) & mask(width),
        _ => unreachable!("logical family covers these opcodes"),
    };
    EvalOutcome { result, flag: None }
}

/// The signed minimum of a width, as sign-extended bits.
fn min_value(width: u32) -> i64 {
    sign_extend(1 << (width - 1), width)
}

/// The closed signed range of a width: [-(2^(width-1)), 2^(width-1)-1].
fn signed_range(width: u32) -> (i128, i128) {
    let bound = 1i128 << (width - 1);
    (-bound, bound - 1)
}

/// Truncates a signed intermediate to the low `width` bits.
fn wrap_i128(value: i128, width: u32) -> u64 {
    ((value as u128) as u64) & mask(width)
}

/// Evaluates one IEEE-754 float operation. `double` selects `f64`
/// (true) or `f32` (false); operands and results are bit patterns of
/// the selected width.
///
/// Returns `None` for non-float opcodes.
///
/// # Panics
///
/// Panics when an `f32` operand does not fit 32 bits, which the
/// construction of the operands guarantees cannot happen.
#[must_use]
pub fn eval_float(opcode: Opcode, double: bool, lhs: u64, rhs: u64) -> Option<EvalOutcome> {
    let evaluate = |a: f64, b: f64| -> Option<EvalOutcome> {
        let value = match opcode {
            Opcode::Add => a + b,
            Opcode::Sub => a - b,
            Opcode::Mul => a * b,
            Opcode::Div => a / b,
            Opcode::Rem => a % b,
            Opcode::Neg => -a,
            _ => return None,
        };
        if double {
            Some(EvalOutcome {
                result: value.to_bits(),
                flag: None,
            })
        } else {
            Some(EvalOutcome {
                result: u64::from((value as f32).to_bits()),
                flag: None,
            })
        }
    };
    if double {
        evaluate(f64::from_bits(lhs), f64::from_bits(rhs))
    } else {
        evaluate(
            f64::from(f32::from_bits(
                u32::try_from(lhs & 0xFFFF_FFFF).expect("f32 operand fits 32 bits"),
            )),
            f64::from(f32::from_bits(
                u32::try_from(rhs & 0xFFFF_FFFF).expect("f32 operand fits 32 bits"),
            )),
        )
    }
}
