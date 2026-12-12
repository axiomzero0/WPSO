// Project-wide Clippy baseline (RES.md 25.2).
#![deny(clippy::all)]
#![warn(clippy::pedantic)]

//! WPSO core: arena allocation, the Tether 0.1 semantic profile, effect
//! classification, and job configuration.
//!
//! # Purpose
//!
//! This crate owns the semantics WPSO preserves. It provides the
//! bounded arenas every hot-path data structure is built on, the
//! evaluator that gives TIR's pure opcodes their exact meaning, the
//! effect classification that decides which instructions the optimizer
//! may rewrite and which stay pinned in the instruction stream, and the
//! validated job configuration that bounds the search.
//!
//! # Responsibilities
//!
//! * [`BoundedArena`]: typed slab allocation with an explicit capacity
//!   and capacity errors, used by the e-graph and extraction engines.
//! * The [`semantics`] module: the Tether 0.1 pure-operation evaluator,
//!   covering checked arithmetic, wrapping arithmetic, bitwise and
//!   shift operations, comparisons with the left operand's signedness,
//!   and logical operations. (Select and the constant opcodes are
//!   pure under the classification but carry no evaluator arm: the
//!   gate's simulator implements their evaluation directly.)
//! * The [`effect`] module: the pinned-versus-pure classification of
//!   TIR opcodes and the rewrite domain of the rule library.
//! * The [`config`] module: the job contract's budgets, objective
//!   weights, and validation settings, all validated on construction.
//!
//! # Architecture
//!
//! The evaluator is expressed over opcode, type kind, bit width, and
//! operand bit patterns, independent of any module's type table, so
//! the constant analysis of the e-graph and the differential
//! validation harness share one definition of TIR semantics. Effect
//! classification is a table over opcodes, not a property of
//! instructions, so adding opcodes is a single reviewed change.
//!
//! # Memory Management
//!
//! [`BoundedArena`] wraps one `Vec` reserved to capacity at
//! construction; `push` is allocation-free until the capacity is
//! reached, at which point it returns an explicit error rather than
//! growing. Callers that legitimately need growth reserve capacity up
//! front from their analysis of the input size; the e-graph treats
//! exhaustion as an ordinary budget outcome.
//!
//! # Error Handling
//!
//! Every fallible operation returns a typed error: [`BoundedArena`]
//! returns [`CapacityError`], configuration returns
//! [`config::ConfigError`], and the evaluator returns `None` for
//! operand combinations outside the defined domain (for example, a
//! wrapping shift by the full width, which is poison in the backend
//! contract).
//!
//! # Extension Points
//!
//! New opcodes extend [`semantics::eval`] and the effect table; new
//! objectives extend [`config::JobConfig`] and its cost weights
//! before any new search behavior exists.
//!
//! # Testing
//!
//! The evaluator is exercised exhaustively over the 8-bit domains
//! (every operand pair for every opcode the evaluator defines, both
//! signednesses), by boundary sets for wider widths, and by targeted
//! cases for the float paths. Configuration has validation tests
//! covering every rejected shape.
//!
//! # Limitations
//!
//! Float evaluation covers the IEEE-754 operations the frontend can
//! produce (add, sub, mul, div, rem); no float rules exist in this
//! stage, so the evaluator's float paths serve differential
//! validation only. Division of the signed minimum by minus one is
//! undefined in the backend contract and evaluates to `None`.
//!
//! # Implementation Status
//!
//! Implemented and unit-tested.

pub mod config;
pub mod effect;
pub mod semantics;

mod arena;

#[cfg(test)]
mod semantics_tests;

pub use arena::{BoundedArena, CapacityError};
