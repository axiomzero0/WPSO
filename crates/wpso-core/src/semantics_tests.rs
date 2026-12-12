// The oracle reinterprets bit patterns by design; the modulo bounds the
// value before the narrowing cast, so the sign-loss, wrap, and
// truncation lints do not apply here.
#![allow(
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation
)]

//! Evaluator tests: exhaustive over the 8-bit domains, boundary sets
//! for wider widths, and targeted protocol cases.
//!
//! The oracle for every identity is the documented backend contract:
//! `checked_*` semantics come from the LLVM `*_with_overflow`
//! intrinsics and the divide and shift flag protocol of
//! `tether-compiler/include/tether/ir/tir.hpp`; wrapping semantics
//! from LLVM's plain (no `nsw`/`nuw`) instructions; comparison
//! signedness from the left operand's type.

use crate::semantics::{EvalOutcome, bit_width, eval, eval_float, mask};
use wpso_tir::model::{Opcode, TypeKind};

/// The independent oracle: computes in `i64`/`u128` (which cannot
/// overflow for widths up to 32 here) and checks the result against
/// the width's own signed or unsigned range, mirroring the LLVM
/// `*_with_overflow` intrinsic semantics without sharing code with
/// the evaluator.
fn rust_checked(opcode: Opcode, signed: bool, a: u64, b: u64, width: u32) -> Option<EvalOutcome> {
    let sign = 64 - width;
    let x = ((a << sign) as i64) >> sign;
    let y = ((b << sign) as i64) >> sign;
    let (value, overflow) = match (opcode, signed) {
        (Opcode::CheckedAdd, true) => {
            let sum = x.wrapping_add(y);
            (
                sum as u64,
                sum < -(1i64 << (width - 1)) || sum > (1i64 << (width - 1)) - 1,
            )
        }
        (Opcode::CheckedAdd, false) => {
            let sum = u128::from(a) + u128::from(b);
            let truncated = (sum % u128::from(mask(width) + 1)) as u64;
            (truncated, sum > u128::from(mask(width)))
        }
        (Opcode::CheckedSub, true) => {
            let difference = x.wrapping_sub(y);
            (
                difference as u64,
                difference < -(1i64 << (width - 1)) || difference > (1i64 << (width - 1)) - 1,
            )
        }
        (Opcode::CheckedSub, false) => (a.wrapping_sub(b), a < b),
        (Opcode::CheckedMul, true) => {
            let product = x.wrapping_mul(y);
            (
                product as u64,
                product < -(1i64 << (width - 1)) || product > (1i64 << (width - 1)) - 1,
            )
        }
        (Opcode::CheckedMul, false) => {
            let product = u128::from(a) * u128::from(b);
            let truncated = (product % u128::from(mask(width) + 1)) as u64;
            (truncated, product > u128::from(mask(width)))
        }
        _ => return None,
    };
    Some(EvalOutcome {
        result: value & mask(width),
        flag: Some(overflow),
    })
}

#[test]
fn checked_arithmetic_matches_rust_oracle_exhaustively_u8_i8() {
    for (kind, signed) in [(TypeKind::U8, false), (TypeKind::I8, true)] {
        for a in 0..=255u64 {
            for b in 0..=255u64 {
                for opcode in [Opcode::CheckedAdd, Opcode::CheckedSub, Opcode::CheckedMul] {
                    let outcome = eval(opcode, kind, a, b).expect("checked arith is total");
                    let oracle = rust_checked(opcode, signed, a, b, 8)
                        .expect("oracle is total for add/sub/mul");
                    assert_eq!(
                        outcome, oracle,
                        "{opcode:?} {kind:?} {a} {b} disagrees with the oracle"
                    );
                }
            }
        }
    }
}

#[test]
fn checked_division_flags_divisor_zero_exhaustively_u8() {
    for a in 0..=255u64 {
        for b in 0..=255u64 {
            let outcome = eval(Opcode::CheckedDiv, TypeKind::U8, a, b).expect("total");
            match a.checked_div(b) {
                Some(expected) => {
                    assert_eq!(outcome.flag, Some(false));
                    assert_eq!(outcome.result, expected);
                }
                None => assert_eq!(outcome.flag, Some(true), "divisor 0 must flag"),
            }
        }
    }
}

#[test]
fn checked_remainder_matches_modulo_exhaustively_u8() {
    for a in 0..=255u64 {
        for b in 0..=255u64 {
            let outcome = eval(Opcode::CheckedRem, TypeKind::U8, a, b).expect("total");
            match a.checked_rem(b) {
                Some(expected) => {
                    assert_eq!(outcome.flag, Some(false));
                    assert_eq!(outcome.result, expected);
                }
                None => assert_eq!(outcome.flag, Some(true)),
            }
        }
    }
}

#[test]
fn checked_shifts_flag_excess_exhaustively_u8() {
    for a in 0..=255u64 {
        for b in 0..=255u64 {
            let left = eval(Opcode::CheckedShl, TypeKind::U8, a, b).expect("total");
            let right = eval(Opcode::CheckedShr, TypeKind::U8, a, b).expect("total");
            if b >= 8 {
                assert_eq!(left.flag, Some(true), "shl {a} {b}");
                assert_eq!(right.flag, Some(true), "shr {a} {b}");
            } else {
                assert_eq!(left.flag, Some(false));
                assert_eq!(right.flag, Some(false));
                assert_eq!(left.result, (a << b) & 0xFF);
                assert_eq!(right.result, a >> b);
            }
        }
    }
}

#[test]
fn signed_shifts_arithmetically() {
    // -16 as i8 = 0xF0; ashr 2 gives -4 = 0xFC.
    let outcome = eval(Opcode::CheckedShr, TypeKind::I8, 0xF0, 2).expect("total");
    assert_eq!(outcome.result, 0xFC);
    assert_eq!(outcome.flag, Some(false));
    // wrapping_shr keeps the arithmetic shift.
    let wrapped = eval(Opcode::WrappingShr, TypeKind::I8, 0xF0, 2).expect("total");
    assert_eq!(wrapped.result, 0xFC);
}

#[test]
fn signed_comparisons_use_left_operand_signedness() {
    // 0xFF is -1 as i8 and 255 as u8.
    let signed_lt = eval(Opcode::CmpLt, TypeKind::I8, 0xFF, 1).expect("total");
    assert_eq!(signed_lt.result, 1, "-1 < 1 signed");
    let unsigned_lt = eval(Opcode::CmpLt, TypeKind::U8, 0xFF, 1).expect("total");
    assert_eq!(unsigned_lt.result, 0, "255 < 1 unsigned");
}

#[test]
fn signed_division_minimum_by_minus_one_is_excluded() {
    assert!(eval(Opcode::CheckedDiv, TypeKind::I8, 0x80, 0xFF).is_none());
    assert!(eval(Opcode::CheckedRem, TypeKind::I8, 0x80, 0xFF).is_none());
    // The wrapping domain has no signed division; every other pair is
    // defined.
    assert!(eval(Opcode::CheckedDiv, TypeKind::I8, 0x80, 0xFE).is_some());
}

#[test]
fn wrapping_shifts_exclude_excess_amounts() {
    assert!(eval(Opcode::WrappingShl, TypeKind::U8, 1, 8).is_none());
    assert!(eval(Opcode::ShiftRight, TypeKind::I8, 1, 9).is_none());
    assert!(eval(Opcode::WrappingShl, TypeKind::U8, 1, 7).is_some());
}

#[test]
fn wrapping_arithmetic_is_modulo_width() {
    let outcome = eval(Opcode::WrappingAdd, TypeKind::U8, 0xFF, 2).expect("total");
    assert_eq!(outcome.result, 1);
    assert_eq!(outcome.flag, None);
    let neg = eval(Opcode::Neg, TypeKind::I8, 0x7F, 0).expect("total");
    assert_eq!(neg.result, 0x81, "-127 as i8 is 0x81");
}

#[test]
fn bitwise_and_logical_domains() {
    let and = eval(Opcode::BitAnd, TypeKind::U32, 0xF0F0, 0x0FF0).expect("total");
    assert_eq!(and.result, 0x00F0);
    let not = eval(Opcode::BitNot, TypeKind::U8, 0x0F, 0).expect("total");
    assert_eq!(not.result, 0xF0);
    let land = eval(Opcode::LogicalAnd, TypeKind::Bool, 1, 1).expect("total");
    assert_eq!(land.result, 1);
    let lnot = eval(Opcode::LogicalNot, TypeKind::Bool, 1, 0).expect("total");
    assert_eq!(lnot.result, 0);
}

#[test]
fn checked_identity_corners_documented_in_rules() {
    // checked_add(x, 0) never overflows; checked_div(x, 1) divides.
    for a in 0..=255u64 {
        let add = eval(Opcode::CheckedAdd, TypeKind::I8, a, 0).expect("total");
        assert_eq!(add.result, a);
        assert_eq!(add.flag, Some(false));
        let div = eval(Opcode::CheckedDiv, TypeKind::I8, a, 1).expect("total");
        assert_eq!(div.result, a);
        assert_eq!(div.flag, Some(false));
        let rem = eval(Opcode::CheckedRem, TypeKind::I8, a, 1).expect("total");
        assert_eq!(rem.result, 0);
        assert_eq!(rem.flag, Some(false));
    }
}

#[test]
fn wider_widths_hit_boundaries() {
    let boundaries = |kind: TypeKind| -> Vec<u64> {
        let width = bit_width(kind);
        vec![
            0,
            1,
            mask(width),
            mask(width) - 1,
            1 << (width - 1),
            (1 << (width - 1)) - 1,
            (1 << (width - 1)) + 1,
        ]
    };
    for kind in [
        TypeKind::I16,
        TypeKind::U16,
        TypeKind::I32,
        TypeKind::U32,
        TypeKind::I64,
        TypeKind::U64,
    ] {
        for a in boundaries(kind) {
            for b in boundaries(kind) {
                for opcode in [
                    Opcode::CheckedAdd,
                    Opcode::CheckedSub,
                    Opcode::CheckedMul,
                    Opcode::CheckedDiv,
                    Opcode::CheckedRem,
                    Opcode::CheckedShl,
                    Opcode::CheckedShr,
                    Opcode::WrappingAdd,
                    Opcode::WrappingSub,
                    Opcode::WrappingMul,
                    Opcode::CmpLt,
                    Opcode::CmpGe,
                ] {
                    // Every combination must either evaluate or be one
                    // of the two documented exclusions.
                    let outcome = eval(opcode, kind, a, b);
                    if matches!(opcode, Opcode::CheckedDiv | Opcode::CheckedRem)
                        && kind.is_signed_integer()
                    {
                        // Minimum by minus one is excluded; everything
                        // else is defined.
                        if a == 1 << (bit_width(kind) - 1) && b == mask(bit_width(kind)) {
                            assert!(outcome.is_none());
                            continue;
                        }
                    }
                    assert!(outcome.is_some(), "{opcode:?} {kind:?} {a} {b}");
                }
            }
        }
    }
}

#[test]
fn float_operations_follow_ieee() {
    let a = f64::to_bits(3.5);
    let b = f64::to_bits(2.0);
    let sum = eval_float(Opcode::Add, true, a, b).expect("add");
    assert_eq!(f64::from_bits(sum.result), 5.5);
    let quotient = eval_float(Opcode::Div, true, a, b).expect("div");
    assert_eq!(f64::from_bits(quotient.result), 1.75);
    let negated = eval_float(Opcode::Neg, true, a, 0).expect("neg");
    assert_eq!(f64::from_bits(negated.result), -3.5);
    assert!(eval_float(Opcode::BitAnd, true, a, b).is_none());
}

#[test]
fn every_evaluated_opcode_is_pinned_exhaustively_u8_i8() {
    // Every opcode the evaluator defines, over every 8-bit operand
    // pair and both signednesses, against small inline oracles: the
    // evaluator's contract, executed exhaustively.
    for (kind, signed) in [(TypeKind::U8, false), (TypeKind::I8, true)] {
        let m = mask(8);
        let (lo, hi) = if signed { (-128i64, 127i64) } else { (0, 255) };
        for a in 0..=255u64 {
            for b in 0..=255u64 {
                let sa = if signed { i64::from(a as i8) } else { a as i64 };
                let sb = if signed { i64::from(b as i8) } else { b as i64 };
                let checked = |result: u64, flag: bool| {
                    Some(EvalOutcome {
                        result: result & m,
                        flag: Some(flag),
                    })
                };
                let plain = |result: u64| {
                    Some(EvalOutcome {
                        result: result & m,
                        flag: None,
                    })
                };
                let shr = if signed {
                    ((sa >> b.min(7)) as u64) & m
                } else {
                    (a >> b.min(7)) & m
                };
                let shl = (a << b.min(7)) & m;
                let division = if b == 0 {
                    checked(0, true)
                } else if signed && sa == -128 && sb == -1 {
                    None
                } else {
                    checked((sa / sb) as u64, false)
                };
                let remainder = if b == 0 {
                    checked(0, true)
                } else if signed && sa == -128 && sb == -1 {
                    None
                } else {
                    checked((sa % sb) as u64, false)
                };
                let cases: [(Opcode, Option<EvalOutcome>); 28] = [
                    (
                        Opcode::CheckedAdd,
                        checked((sa + sb) as u64, !(lo..=hi).contains(&(sa + sb))),
                    ),
                    (
                        Opcode::CheckedSub,
                        checked((sa - sb) as u64, !(lo..=hi).contains(&(sa - sb))),
                    ),
                    (
                        Opcode::CheckedMul,
                        checked((sa * sb) as u64, !(lo..=hi).contains(&(sa * sb))),
                    ),
                    (Opcode::CheckedDiv, division),
                    (Opcode::CheckedRem, remainder),
                    (
                        Opcode::CheckedShl,
                        checked(if b >= 8 { a } else { shl }, b >= 8),
                    ),
                    (
                        Opcode::CheckedShr,
                        checked(if b >= 8 { a } else { shr }, b >= 8),
                    ),
                    (Opcode::WrappingAdd, plain(a.wrapping_add(b))),
                    (Opcode::WrappingSub, plain(a.wrapping_sub(b))),
                    (Opcode::WrappingMul, plain(a.wrapping_mul(b))),
                    (Opcode::ShiftLeft, if b >= 8 { None } else { plain(shl) }),
                    (Opcode::ShiftRight, if b >= 8 { None } else { plain(shr) }),
                    (Opcode::WrappingShl, if b >= 8 { None } else { plain(shl) }),
                    (Opcode::WrappingShr, if b >= 8 { None } else { plain(shr) }),
                    (Opcode::BitAnd, plain(a & b)),
                    (Opcode::BitOr, plain(a | b)),
                    (Opcode::BitXor, plain(a ^ b)),
                    (Opcode::Neg, plain(a.wrapping_neg())),
                    (Opcode::BitNot, plain(!a)),
                    (Opcode::CmpEq, plain(u64::from(sa == sb))),
                    (Opcode::CmpNe, plain(u64::from(sa != sb))),
                    (Opcode::CmpLt, plain(u64::from(sa < sb))),
                    (Opcode::CmpLe, plain(u64::from(sa <= sb))),
                    (Opcode::CmpGt, plain(u64::from(sa > sb))),
                    (Opcode::CmpGe, plain(u64::from(sa >= sb))),
                    (Opcode::LogicalAnd, plain(u64::from(a & b != 0))),
                    (Opcode::LogicalOr, plain(u64::from(a | b != 0))),
                    (Opcode::LogicalNot, plain(u64::from(a & 1 == 0))),
                ];
                for (opcode, expected) in cases {
                    assert_eq!(
                        eval(opcode, kind, a, b),
                        expected,
                        "{opcode:?} {kind:?} ({a}, {b})"
                    );
                }
            }
        }
    }
}
