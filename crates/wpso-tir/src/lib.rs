// Project-wide Clippy baseline (RES.md 25.2).
#![deny(clippy::all)]
#![warn(clippy::pedantic)]

//! WPSO TIR adapter: Tether intermediate representation model, textual
//! interchange format, and input verification.
//!
//! # Purpose
//!
//! This crate owns the representation of the Tether intermediate
//! representation (TIR) as consumed and produced by WPSO, the textual
//! interchange format TIR-TXT-1 used to cross the process boundary to the
//! Tether compiler frontend, and the input verifier that every loaded
//! module must pass before optimization.
//!
//! # Responsibilities
//!
//! * Define the TIR data model: opcodes, types, values, instructions,
//!   blocks, functions, structs, and modules, mirroring
//!   `tether-compiler/include/tether/ir/tir.hpp`.
//! * Parse TIR-TXT-1 text into the model and print the model back to
//!   TIR-TXT-1 deterministically.
//! * Verify a module: per-opcode operand shape, single definitions,
//!   def-before-use with dominance, control-flow integrity, the
//!   checked-arithmetic panic protocol, and the join-cell protocol.
//!
//! # Architecture
//!
//! The model is arena-indexed: types live in a module-level type table and
//! are referenced by [`TypeId`]; value definitions live in a module-level
//! definition table keyed by [`ValueId`]. The C++ TIR overloads three
//! instruction fields for different meanings per opcode (`rhs` holds the
//! false edge of `cond_branch`, `target_block` holds the false value of
//! `select`); this model separates those into dedicated fields so the Rust
//! type system prevents cross-protocol field misuse. The mapping is part
//! of the documented interchange format.
//!
//! # Data Structures
//!
//! [`Module`] owns every table. Instructions reference values by
//! [`ValueId`] and blocks by [`BlockId`], both plain indices, so
//! instructions are small and copyable. Instruction operand lists for
//! calls use boxed slices allocated once during parsing.
//!
//! # Memory Management
//!
//! Parsing and printing are one-shot cold paths and may allocate through
//! the standard allocator with documented growth; the optimizer's hot
//! paths live in the `wpso-opt` crate and never touch this crate's model
//! mutably.
//!
//! # Error Handling
//!
//! [`ParseError`] reports one syntax error with line and column.
//! [`VerifyError`] reports one structural or protocol violation with the
//! function, block, and value involved. Both are data; neither panics.
//!
//! # Extension Points
//!
//! [`Opcode`], [`TypeKind`], [`AtomicOrdering`], and [`RmwOp`] are closed
//! enumerations matching the TIR contract; extending them means extending
//! the TIR contract itself, at which point the format version in
//! `docs/tir-text-format.md` must be raised.
//!
//! # Testing
//!
//! Unit tests cover the parser, printer, round-trip, and every verifier
//! check with a positive and a negative case. Integration tests in the
//! workspace `tests/` directory drive real frontend output through the
//! adapter.
//!
//! # Limitations
//!
//! The verifier checks structure and protocol, not the full type
//! discipline of the frontend (for example, that a store's value type
//! matches the loaded cell's element type). The frontend guarantees those
//! properties upstream; WPSO preserves them by never rewriting the
//! instructions that carry them.
//!
//! # Implementation Status
//!
//! Implemented and unit-tested.

pub mod model;
pub mod parse;
pub mod print;
pub mod verify;

#[cfg(test)]
mod tests;

pub use model::{
    AtomicOrdering, BlockId, Function, Instruction, InstructionFlags, Module, Opcode, Param, RmwOp,
    Struct, TirType, TypeId, TypeKind, ValueDef, ValueId,
};
pub use parse::{ParseError, Parser};
pub use print::print_module;
pub use verify::{DominanceError, JoinCellError, Verifier, VerifyError, VerifyReport};
