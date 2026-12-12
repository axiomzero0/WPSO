//! Least-cost extraction of e-classes.
//!
//! # How It Works
//!
//! [`Extractor`] computes, for every e-class, the cost of its cheapest
//! member: the node's static weight plus the computed costs of its
//! child classes, memoized over the class DAG. [`best_node`](Extractor::best_node)
//! returns that member; ties break toward the lower node id, which
//! keeps extraction deterministic.
//!
//! # Why It Works
//!
//! The class DAG is acyclic under this rule catalog (no rule adds a
//! node whose children reference the matched class), and the extractor
//! carries a visiting guard that excludes in-progress classes anyway,
//! so the recursive cost computation terminates on any input.
//!
//! # Performance
//!
//! O(nodes + classes) time; the cost memo and the visiting guard are
//! allocated once per extractor. Extraction is a cold pass after
//! saturation.

use wpso_core::config::CostWeights;
use wpso_tir::model::{Opcode, TypeKind};

use crate::egraph::{ClassId, EGraph, Node, NodeId, Symbol};

/// The static weight of a node symbol under the job's cost model.
#[must_use]
pub fn symbol_weight(symbol: &Symbol, weights: &CostWeights) -> u64 {
    match symbol {
        Symbol::Const { kind, .. } => {
            if matches!(kind, TypeKind::F32 | TypeKind::F64) {
                u64::from(weights.float_op)
            } else {
                u64::from(weights.const_int)
            }
        }
        Symbol::ConstBool(_) => u64::from(weights.const_int),
        Symbol::Leaf(_) => u64::from(weights.opaque_leaf),
        Symbol::Op { opcode, .. } => u64::from(opcode_weight(*opcode, weights)),
    }
}

/// The static weight of one opcode under the job's cost model.
#[must_use]
pub fn opcode_weight(opcode: Opcode, weights: &CostWeights) -> u32 {
    match opcode {
        Opcode::ConstInt | Opcode::ConstChar | Opcode::ConstBool => weights.const_int,
        Opcode::ConstFloat | Opcode::Add | Opcode::Sub => weights.float_op,
        Opcode::Mul | Opcode::WrappingMul => weights.int_mul,
        Opcode::Div | Opcode::Rem => weights.int_div,
        Opcode::CheckedAdd | Opcode::CheckedSub | Opcode::CheckedShl | Opcode::CheckedShr => {
            weights.checked_simple
        }
        Opcode::CheckedMul => weights.checked_mul,
        Opcode::CheckedDiv | Opcode::CheckedRem => weights.checked_div,
        _ => weights.int_simple,
    }
}

/// Extracts least-cost nodes from an e-graph.
pub struct Extractor<'g> {
    graph: &'g EGraph,
    weights: CostWeights,
    /// Memoized class costs; `None` until computed.
    cost: Vec<Option<u64>>,
}

impl<'g> Extractor<'g> {
    /// Creates an extractor over the graph with the given weights.
    #[must_use]
    pub fn new(graph: &'g EGraph, weights: CostWeights) -> Self {
        Self {
            graph,
            weights,
            cost: vec![None; graph.class_count()],
        }
    }

    /// The cheapest member node of a class, breaking ties toward the
    /// lower node id. Classes with no admissible member return `None`.
    pub fn best_node(&mut self, class: ClassId) -> Option<NodeId> {
        let class = self.graph.canonical(class);
        let mut best: Option<(u64, NodeId)> = None;
        for index in 0..self.graph.node_count() {
            let node = self.graph.node(index);
            if self.graph.canonical(node.class()) != class {
                continue;
            }
            // Every member competes with its own cost - the node's
            // static weight plus its child classes' memoized costs -
            // not with the class-level memo, so the cost model
            // actually selects the member (a folded constant beats
            // the operation that computes it).
            let Some(cost) = self.member_cost(index) else {
                continue;
            };
            let candidate = NodeId(u32::try_from(index).ok()?);
            let better = match best {
                None => true,
                Some((current_cost, current_node)) => {
                    cost < current_cost || (cost == current_cost && candidate.0 < current_node.0)
                }
            };
            if better {
                best = Some((cost, candidate));
            }
        }
        best.map(|(_, node)| node)
    }

    /// The cost of one node on its own: the symbol's static weight
    /// plus the child classes' costs. A child with no admissible
    /// member makes this member inadmissible.
    fn member_cost(&mut self, index: usize) -> Option<u64> {
        let node = self.graph.node(index);
        let mut total = symbol_weight(node.symbol(), &self.weights);
        for child in node.children() {
            let child_class = self.graph.canonical(*child);
            let child_cost = self.class_cost(child_class);
            if child_cost == u64::MAX {
                return None;
            }
            total = total.saturating_add(child_cost);
        }
        Some(total)
    }

    /// The computed cost of a class, or `u64::MAX` when no member is
    /// admissible.
    pub fn class_cost(&mut self, class: ClassId) -> u64 {
        let class = self.graph.canonical(class);
        let mut visiting = vec![false; self.graph.class_count()];
        let cost = self.class_cost_inner(class, &mut visiting);
        cost.unwrap_or(u64::MAX)
    }

    fn node_cost(&mut self, index: usize, visiting: &mut [bool]) -> Option<u64> {
        let node = self.graph.node(index);
        let class = self.graph.canonical(node.class());
        if visiting[class.0 as usize] {
            // Cycle guard: this member is excluded from extraction.
            return None;
        }
        if let Some(cost) = self.cost[class.0 as usize] {
            return Some(cost);
        }
        visiting[class.0 as usize] = true;
        let mut total = symbol_weight(node.symbol(), &self.weights);
        for child in node.children() {
            let child_class = self.graph.canonical(*child);
            let child_cost = self.class_cost_inner(child_class, visiting)?;
            total = total.saturating_add(child_cost);
        }
        visiting[class.0 as usize] = false;
        let value = self.cost[class.0 as usize].map_or(total, |known| known.min(total));
        self.cost[class.0 as usize] = Some(value);
        Some(value)
    }

    fn class_cost_inner(&mut self, class: ClassId, visiting: &mut [bool]) -> Option<u64> {
        if let Some(cost) = self.cost[class.0 as usize] {
            return Some(cost);
        }
        if visiting[class.0 as usize] {
            return None;
        }
        let mut best: Option<u64> = None;
        for index in 0..self.graph.node_count() {
            let node = self.graph.node(index);
            if self.graph.canonical(node.class()) != class {
                continue;
            }
            if let Some(cost) = self.node_cost(index, visiting) {
                best = Some(best.map_or(cost, |current: u64| current.min(cost)));
            }
        }
        best
    }

    /// Reads the node at `index` (helper for rebuild).
    #[must_use]
    pub fn node(&self, index: usize) -> Node {
        self.graph.node(index)
    }
}
