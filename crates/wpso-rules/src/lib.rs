// Project-wide Clippy baseline (RES.md 25.2).
#![deny(clippy::all)]
#![warn(clippy::pedantic)]

//! The verified rewrite rule library.
//!
//! # Purpose
//!
//! This crate owns the rewrite rules the superoptimizer applies. Every
//! rule is a pair of pattern trees plus recorded side conditions and a
//! proof statement; the property tests evaluate each rule's two trees
//! over the evaluator's semantics and reject any disagreement. The
//! e-graph engine never invents rewrites: saturation can only apply
//! rules from this catalog (WPSO design section 14.7).
//!
//! # Responsibilities
//!
//! * The pattern language: [`Pat`] trees over variables, constants of
//!   the enclosing node's kind, boolean constants, and projections of
//!   pure operations.
//! * The rule record: [`Rule`] with a stable identifier, left and
//!   right patterns, side conditions, the projection the rule
//!   produces, and the proof statement.
//! * The catalog: [`catalog()`] returns every admitted rule in a
//!   fixed, documented order that makes saturation deterministic.
//! * The evaluation harness: [`eval_pat`] interprets a pattern over
//!   concrete operand bits, used by the property tests.
//!
//! # Architecture
//!
//! Patterns describe nodes of one type kind: the kind of the node the
//! left pattern is matched against. Constants in patterns (`zero`,
//! `one`, `ones`) are kind-relative, so one rule covers every integer
//! width and signedness. Checked operations produce two values (the
//! wrapped result and the trap flag), so a checked identity is two
//! rules: one over the result projection and one over the flag
//! projection ([`Proj`]). Side conditions restrict a rule's kind
//! domain (for example, the unsigned comparison fold against zero).
//!
//! # Why the rules are correct
//!
//! Every rule states its proof in the `proof` field; the proofs are
//! algebraic identities over the evaluator's semantics: wrapping
//! arithmetic is arithmetic modulo 2^w, so commutativity,
//! associativity, and the identity and annihilation elements hold
//! exactly; bitwise operations are Boolean algebras on bits; the
//! checked-operation identities choose operand values for which the
//! trap flag is provably false (x+0, x-0, x-x, x*1, x*0, x/1, x%1,
//! x<<0, x>>0 cannot overflow, divide by zero, or shift excessively
//! for any width and signedness). The property tests execute each
//! proof mechanically over exhaustive 8-bit domains and boundary sets
//! for wider widths.
//!
//! # Extension Points
//!
//! New rules are new [`Rule`] records with proofs and property tests;
//! the catalog order is part of the deterministic saturation contract,
//! so insertions append rather than reorder.
//!
//! # Testing
//!
//! `catalog_tests` drives every rule over every applicable type kind:
//! exhaustively for 8-bit kinds, over a deterministic boundary-plus-
//! pseudorandom set for wider kinds, comparing result bits and, for
//! flag rules, the flag projection.
//!
//! # Implementation Status
//!
//! Implemented and property-tested.

pub mod catalog;
pub mod pattern;

#[cfg(test)]
mod catalog_tests;

pub use catalog::catalog;
pub use pattern::{Cond, Pat, Proj, Rule, RuleId, eval_pat};
