// Project-wide Clippy baseline (RES.md 25.2).
#![deny(clippy::all)]
#![warn(clippy::pedantic)]

//! The optimizer engine: block e-graphs, saturation, extraction,
//! block and function rebuild, the acceptance gate, and the job
//! report.
//!
//! # Purpose
//!
//! This crate turns one verified TIR module into an improved, verified
//! TIR module: it builds one e-graph per basic block over the block's
//! pure dataflow, saturates it with the verified rule catalog under
//! explicit budgets, extracts the least-cost implementation of every
//! needed value, rebuilds the function with effectful instructions
//! pinned in order, and admits the result only through the acceptance
//! gate: structural re-verification, a rule-log audit, and
//! differential validation of every rewritten block.
//!
//! # Responsibilities
//!
//! * [`egraph`]: the hash-consed e-graph with union-find, congruence
//!   rebuild, and constant analysis.
//! * [`saturation`]: building a block graph from TIR and applying the
//!   rule catalog under budgets.
//! * [`extract`]: least-cost extraction per e-class under the job's
//!   cost weights.
//! * [`rebuild`]: function rebuild with live-out materialization and
//!   deterministic value renumbering.
//! * [`gate`]: the acceptance gate.
//! * [`report`]: the job report.
//!
//! # Memory Management
//!
//! E-graphs, extraction scratch, and the rebuild map are reserved up
//! front from the input's instruction counts; the saturation loop
//! allocates nothing (all pushes go through bounded arenas and
//! capacity-reserved vectors, so exhaustion is a reported budget
//! outcome, never an allocation).
//!
//! # Error Handling
//!
//! Every failure is typed: [`BudgetOutcome`] reports which budget a
//! block exhausted, [`gate::GateError`] reports acceptance failures,
//! and rebuild reports nothing because it is total.
//!
//! # Testing
//!
//! Unit tests per module; crate-level tests drive TIR text through
//! the full optimize-verify path.
//!
//! # Implementation Status
//!
//! Implemented; loop-level and interprocedural search are not part of
//! this stage (see the stub inventory).

pub mod egraph;
pub mod extract;
pub mod gate;
pub mod rebuild;
pub mod report;
pub mod saturation;

/// Reports which budget a saturation stopped at, when it stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct BudgetOutcome {
    /// The e-node capacity was reached before saturation.
    pub node_capacity: bool,
    /// The rule-application cap was reached.
    pub applications: bool,
    /// The iteration cap was reached without a fixpoint.
    pub iterations: bool,
}

impl BudgetOutcome {
    /// Whether every budget was respected and saturation reached a
    /// fixpoint.
    #[must_use]
    pub const fn is_saturated(&self) -> bool {
        !self.node_capacity && !self.applications && !self.iterations
    }
}
