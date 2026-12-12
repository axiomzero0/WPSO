//! Effect classification of TIR opcodes for the optimizer.
//!
//! # How It Works
//!
//! Every TIR opcode falls into exactly one of three classes for the
//! optimizer:
//!
//! * [`Class::Pinned`] — the instruction stays in the block's
//!   instruction stream in its original position: it reads or writes
//!   memory, interacts with the environment, terminates the block,
//!   or carries ownership semantics the frontend owns. Its operand
//!   values may still be rewritten to extracted representatives.
//! * [`Class::Pure`] — the instruction only computes a value from its
//!   operands. It enters the block's e-graph and may be rewritten,
//!   eliminated when unused, or scheduled at the position of first
//!   need.
//! * [`Class::Opaque`] — the instruction computes a value the rule
//!   library does not reason about (loads, calls, ownership
//!   transfers). It stays pinned like a pinned instruction, and its
//!   result joins the e-graph as a leaf: an equivalence class with no
//!   rewrite rules, but full participation in common-subexpression
//!   merging through congruence.
//!
//! # Why It Works
//!
//! The classes follow the backend contract: pinned opcodes are exactly
//! those whose LLVM lowering reads or writes state or terminates a
//! block, so moving them could change observable behavior; pure
//! opcodes are exactly those whose lowering is a total function of
//! their operand bits, so they may be recomputed anywhere after their
//! operand definitions. Loads are opaque rather than pure because a
//! load's value depends on memory state, which the stores around it
//! can change; keeping loads pinned preserves their order relative to
//! every store.
//!
//! # Performance
//!
//! Classification is a `const`-friendly match over opcodes; O(1) with
//! no allocation.

use wpso_tir::model::Opcode;

/// The optimizer class of one opcode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    /// Stays in the instruction stream; operands may be rewritten.
    Pinned,
    /// Enters the e-graph as a rewritable computation.
    Pure,
    /// Stays in the instruction stream; its result is an e-graph leaf.
    Opaque,
}

/// Classifies one opcode.
#[must_use]
pub const fn classify(opcode: Opcode) -> Class {
    match opcode {
        // Pinned: block terminators, memory reads and writes, allocas,
        // environment interaction, and ownership semantics. These stay
        // in the instruction stream in their original positions.
        Opcode::Branch
        | Opcode::CondBranch
        | Opcode::Ret
        | Opcode::Unreachable
        | Opcode::Store
        | Opcode::AtomicStore
        | Opcode::VolatileStore
        | Opcode::AtomicRmw
        | Opcode::Fence
        | Opcode::AllocaStack
        | Opcode::AllocaStatic
        | Opcode::CallDirect
        | Opcode::CallIndirect
        | Opcode::CallExtern
        | Opcode::DropOwned => Class::Pinned,
        // Opaque: value-producing but state-dependent (loads and
        // ownership transfers); the result joins the e-graph as a
        // leaf without rewrite rules.
        Opcode::Load
        | Opcode::AtomicLoad
        | Opcode::VolatileLoad
        | Opcode::CopyValue
        | Opcode::MoveValue => Class::Opaque,
        // Pure computations over integer and bool operands.
        Opcode::ConstInt
        | Opcode::ConstChar
        | Opcode::ConstBool
        | Opcode::CheckedAdd
        | Opcode::CheckedSub
        | Opcode::CheckedMul
        | Opcode::CheckedDiv
        | Opcode::CheckedRem
        | Opcode::CheckedShl
        | Opcode::CheckedShr
        | Opcode::WrappingAdd
        | Opcode::WrappingSub
        | Opcode::WrappingMul
        | Opcode::WrappingShl
        | Opcode::WrappingShr
        | Opcode::BitAnd
        | Opcode::BitOr
        | Opcode::BitXor
        | Opcode::ShiftLeft
        | Opcode::ShiftRight
        | Opcode::CmpEq
        | Opcode::CmpNe
        | Opcode::CmpLt
        | Opcode::CmpLe
        | Opcode::CmpGt
        | Opcode::CmpGe
        | Opcode::LogicalAnd
        | Opcode::LogicalOr
        | Opcode::LogicalNot
        | Opcode::BitNot
        | Opcode::Neg
        | Opcode::Select
        // Float constants and float arithmetic are pure under strict
        // semantics; no float rewrites exist in this stage, but they
        // participate in congruence-based merging.
        | Opcode::ConstFloat
        | Opcode::Add
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Rem
        // Casts are pure; no cast rewrites exist in this stage, but
        // congruence merging applies.
        | Opcode::CastBitcast
        | Opcode::CastTrunc
        | Opcode::CastExtend
        | Opcode::CastIntToPtr
        | Opcode::CastPtrToInt => Class::Pure,
    }
}

/// Whether the opcode defines a value that joins the e-graph: pure or
/// opaque opcodes with a result.
#[must_use]
pub const fn defines_graph_value(opcode: Opcode) -> bool {
    matches!(classify(opcode), Class::Pure | Class::Opaque)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_opcode_is_classified_exactly_once() {
        // The match in classify is exhaustive over Opcode; reaching here
        // with an unknown opcode is a compile error. This test pins the
        // classification of representative members.
        assert_eq!(classify(Opcode::Store), Class::Pinned);
        assert_eq!(classify(Opcode::Ret), Class::Pinned);
        assert_eq!(classify(Opcode::CallDirect), Class::Pinned);
        assert_eq!(classify(Opcode::DropOwned), Class::Pinned);
        assert_eq!(classify(Opcode::AllocaStack), Class::Pinned);
        assert_eq!(classify(Opcode::Load), Class::Opaque);
        assert_eq!(classify(Opcode::CopyValue), Class::Opaque);
        assert_eq!(classify(Opcode::CheckedAdd), Class::Pure);
        assert_eq!(classify(Opcode::ConstInt), Class::Pure);
        assert_eq!(classify(Opcode::Select), Class::Pure);
        assert_eq!(classify(Opcode::CastTrunc), Class::Pure);
    }

    #[test]
    fn pins_every_memory_and_environment_opcode() {
        for opcode in [
            Opcode::Store,
            Opcode::AtomicLoad,
            Opcode::AtomicStore,
            Opcode::AtomicRmw,
            Opcode::VolatileLoad,
            Opcode::VolatileStore,
            Opcode::Fence,
        ] {
            assert_ne!(classify(opcode), Class::Pure, "{opcode:?} must not be pure");
        }
    }
}
