//! Block e-graph construction and rule saturation.
//!
//! # How It Works
//!
//! [`build_block_graph`] builds one e-graph for one basic block:
//! every pure definition becomes an e-node whose children are the
//! operand values' classes; every checked definition contributes the
//! wrapped-result node and the trap-flag node; every block input and
//! pinned definition becomes an opaque leaf class. [`saturate`] runs
//! the fixed-point loop: apply every catalog rule to every node in
//! catalog order, fold constants through the evaluator, rebuild the
//! congruence closure, and repeat until nothing changes or a budget
//! stops the loop.
//!
//! # Why It Works
//!
//! Rule application unions only what a verified rule proves equal,
//! and congruence merging unifies only structurally equal nodes over
//! equal classes, so every class keeps computing one value from equal
//! inputs. The application counters record every rule that fired,
//! which the acceptance gate audits against the catalog.
//!
//! # Determinism
//!
//! Rules apply in catalog order and nodes are visited in id order;
//! e-graph storage is deterministic (see the e-graph module), so
//! saturation is a pure function of the block and the catalog.
//!
//! # Memory Management
//!
//! The e-graph is reserved to capacity before the loop, bindings use
//! a fixed-size array, and counters are plain integers; the
//! saturation loop performs no allocation. Replacement construction
//! reuses the graph's bounded slabs.
//!
//! # Errors
//!
//! [`SaturationStats::outcome`] reports which budget stopped the
//! loop; the graph stays usable at its last consistent state.

use std::collections::BTreeMap;

use wpso_core::effect::{Class, classify};
use wpso_rules::pattern::{Pat, Proj, Rule};
use wpso_tir::model::{Instruction, Opcode, TypeKind, ValueId};

use crate::BudgetOutcome;
use crate::egraph::{ClassId, ConstValue, EGraph, Node, NodeId, Symbol};

/// A block's e-graph plus the value-to-class map built with it.
pub struct BlockGraph {
    /// The block's e-graph.
    pub graph: EGraph,
    /// The class of every value visible in the block: definitions of
    /// the block and leaves from outside it.
    pub value_class: BTreeMap<ValueId, ClassId>,
    /// The original value id every instruction-derived node was
    /// built from (result projections carry the result, flag
    /// projections the aux); rule-created nodes have no entry.
    /// The rebuild reuses these ids so a rebuilt block keeps the
    /// numbering its input already had.
    pub node_origin: BTreeMap<NodeId, ValueId>,
    /// The flag class of every checked instruction, keyed by its
    /// result value: the rebuild consults it to decide whether a
    /// checked result projection may materialize as the unchecked
    /// counterpart (a decided non-trap flag).
    pub checked_flags: BTreeMap<ValueId, ClassId>,
}

/// Statistics of one block's saturation.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct SaturationStats {
    /// Total rule applications, including constant folds.
    pub applications: usize,
    /// Applications per rule name, ordered by catalog order of first
    /// hit.
    pub per_rule: Vec<(&'static str, usize)>,
    /// Which budget stopped the loop, if any.
    pub outcome: BudgetOutcome,
    /// Saturation rounds run.
    pub iterations: usize,
    /// Live e-nodes after saturation.
    pub nodes: usize,
    /// Live e-classes after saturation.
    pub classes: usize,
}

/// The constant-fold pseudo-rule name recorded in the statistics.
pub const CONST_EVAL_RULE: &str = "const.eval";

impl SaturationStats {
    /// Records one application of `name`.
    fn record(&mut self, name: &'static str) {
        self.applications += 1;
        for (rule, count) in &mut self.per_rule {
            if *rule == name {
                *count += 1;
                return;
            }
        }
        self.per_rule.push((name, 1));
    }

    /// Records one constant fold.
    fn record_fold(&mut self) {
        self.record(CONST_EVAL_RULE);
    }
}

/// Builds the block e-graph for `instructions` of the function.
/// `value_type` resolves a value id to its recorded type kind.
/// Values used but not defined as pure in the block (parameters,
/// other-block definitions, and pinned results) become leaf classes.
///
/// # Errors
///
/// Returns the e-graph capacity error when the block needs more
/// nodes than `capacity`; nothing is built then.
pub fn build_block_graph(
    instructions: &[Instruction],
    value_type: &dyn Fn(ValueId) -> Option<TypeKind>,
    capacity: usize,
) -> Result<BlockGraph, wpso_core::CapacityError> {
    let mut graph = EGraph::with_capacity(capacity);
    let mut value_class: BTreeMap<ValueId, ClassId> = BTreeMap::new();
    let mut node_origin: BTreeMap<NodeId, ValueId> = BTreeMap::new();
    let mut checked_flags: BTreeMap<ValueId, ClassId> = BTreeMap::new();
    for instruction in instructions {
        let result = instruction.result;
        match classify(instruction.opcode) {
            Class::Pure => {
                let Some(result) = result else { continue };
                let kind = value_type(result).unwrap_or(TypeKind::U32);
                add_pure_definition(
                    instruction,
                    result,
                    kind,
                    &mut graph,
                    &mut value_class,
                    &mut node_origin,
                    &mut checked_flags,
                )?;
            }
            Class::Opaque => {
                // Pinned but value-producing: the result is a leaf.
                if let Some(result) = result {
                    let class = leaf_class(&mut graph, &mut value_class, result)?;
                    value_class.insert(result, class);
                }
            }
            Class::Pinned => {}
        }
    }
    Ok(BlockGraph {
        graph,
        value_class,
        node_origin,
        checked_flags,
    })
}

/// The class of a value outside the block's pure dataflow: params,
/// other-block definitions, and pinned results join the graph as one
/// opaque leaf class per value.
fn leaf_class(
    graph: &mut EGraph,
    value_class: &mut BTreeMap<ValueId, ClassId>,
    value: ValueId,
) -> Result<ClassId, wpso_core::CapacityError> {
    if let Some(class) = value_class.get(&value) {
        return Ok(*class);
    }
    let (_, class) = graph.add_node(Symbol::Leaf(value), &[])?;
    value_class.insert(value, class);
    Ok(class)
}

/// Adds one pure definition's e-nodes to the graph: constants become
/// constant nodes, operand-taking definitions become operation nodes
/// over their operand classes, and a checked definition contributes
/// the trap-flag node plus its flag class.
fn add_pure_definition(
    instruction: &Instruction,
    result: ValueId,
    kind: TypeKind,
    graph: &mut EGraph,
    value_class: &mut BTreeMap<ValueId, ClassId>,
    node_origin: &mut BTreeMap<NodeId, ValueId>,
    checked_flags: &mut BTreeMap<ValueId, ClassId>,
) -> Result<(), wpso_core::CapacityError> {
    match instruction.opcode {
        Opcode::ConstInt | Opcode::ConstChar => {
            let (node, class) = graph.add_node(
                Symbol::Const {
                    kind,
                    bits: instruction.const_bits,
                },
                &[],
            )?;
            node_origin.insert(node, result);
            value_class.insert(result, class);
        }
        Opcode::ConstBool => {
            let (node, class) =
                graph.add_node(Symbol::ConstBool(instruction.const_bits != 0), &[])?;
            node_origin.insert(node, result);
            value_class.insert(result, class);
        }
        Opcode::ConstFloat => {
            // Float constants are constant nodes like the integer
            // ones: no float rewrites exist so no rule matches
            // them, but the rebuild can materialize the defining
            // instruction (a leaf here would never be re-emitted
            // and the rebuilt module would reference an undefined
            // value).
            let (node, class) = graph.add_node(
                Symbol::Const {
                    kind,
                    bits: instruction.const_bits,
                },
                &[],
            )?;
            node_origin.insert(node, result);
            value_class.insert(result, class);
        }
        Opcode::Neg
        | Opcode::BitNot
        | Opcode::LogicalNot
        | Opcode::CastBitcast
        | Opcode::CastTrunc
        | Opcode::CastExtend
        | Opcode::CastIntToPtr
        | Opcode::CastPtrToInt => {
            let Some(operand) = instruction.lhs else {
                return Ok(());
            };
            let lhs = leaf_class(graph, value_class, operand)?;
            let (node, class) = graph.add_node(
                Symbol::Op {
                    opcode: instruction.opcode,
                    flag: false,
                    kind,
                },
                &[lhs],
            )?;
            node_origin.insert(node, result);
            value_class.insert(result, class);
        }
        Opcode::Select => {
            let (Some(cond), Some(true_value), Some(false_value)) =
                (instruction.lhs, instruction.rhs, instruction.select_false)
            else {
                return Ok(());
            };
            let cond_class = leaf_class(graph, value_class, cond)?;
            let true_class = leaf_class(graph, value_class, true_value)?;
            let false_class = leaf_class(graph, value_class, false_value)?;
            let (node, class) = graph.add_node(
                Symbol::Op {
                    opcode: Opcode::Select,
                    flag: false,
                    kind,
                },
                &[cond_class, true_class, false_class],
            )?;
            node_origin.insert(node, result);
            value_class.insert(result, class);
        }
        _ => {
            add_binary_definition(
                instruction,
                result,
                kind,
                graph,
                value_class,
                node_origin,
                checked_flags,
            )?;
        }
    }
    Ok(())
}

/// Adds a binary pure definition and, when it is a checked
/// operation, its trap-flag node and flag-class entry.
fn add_binary_definition(
    instruction: &Instruction,
    result: ValueId,
    kind: TypeKind,
    graph: &mut EGraph,
    value_class: &mut BTreeMap<ValueId, ClassId>,
    node_origin: &mut BTreeMap<NodeId, ValueId>,
    checked_flags: &mut BTreeMap<ValueId, ClassId>,
) -> Result<(), wpso_core::CapacityError> {
    let (Some(lhs_value), Some(rhs_value)) = (instruction.lhs, instruction.rhs) else {
        return Ok(());
    };
    let lhs = leaf_class(graph, value_class, lhs_value)?;
    let rhs = leaf_class(graph, value_class, rhs_value)?;
    let (node, class) = graph.add_node(
        Symbol::Op {
            opcode: instruction.opcode,
            flag: false,
            kind,
        },
        &[lhs, rhs],
    )?;
    node_origin.insert(node, result);
    value_class.insert(result, class);
    if instruction.aux_defines_checked() {
        let (flag_node, flag_class) = graph.add_node(
            Symbol::Op {
                opcode: instruction.opcode,
                flag: true,
                kind,
            },
            &[lhs, rhs],
        )?;
        if let Some(aux) = instruction.aux {
            node_origin.insert(flag_node, aux);
            value_class.insert(aux, flag_class);
        }
        checked_flags.insert(result, flag_class);
    }
    Ok(())
}

/// Saturates the block graph with the rule catalog under the given
/// budgets. Rules apply in catalog order and nodes are visited in id
/// order; constant folding runs through the evaluator and is recorded
/// under the synthetic rule name `const.eval`.
pub fn saturate(
    block: &mut BlockGraph,
    rules: &[Rule],
    max_applications: usize,
    max_iterations: usize,
) -> SaturationStats {
    let mut stats = SaturationStats::default();
    if max_applications == 0 {
        // A zero budget admits no application at all; checking
        // after applying would overshoot by one.
        stats.outcome.applications = true;
        return finalize(block, stats);
    }
    for round in 0..max_iterations {
        let mut progress = false;
        // Phase 1: catalog rules.
        for rule in rules {
            let mut node_index = 0;
            while node_index < block.graph.node_count() {
                let node = block.graph.node(node_index);
                if apply_rule_once(block, rule, node, &mut stats) {
                    progress = true;
                    if stats.applications >= max_applications {
                        stats.outcome.applications = true;
                        stats.iterations = round + 1;
                        return finalize(block, stats);
                    }
                }
                node_index += 1;
            }
        }
        // Phase 2: constant folding through the evaluator.
        if fold_constants(block, &mut stats) {
            progress = true;
            if stats.applications >= max_applications {
                stats.outcome.applications = true;
                stats.iterations = round + 1;
                return finalize(block, stats);
            }
        }
        // Phase 3: congruence rebuild.
        if let Ok(fixed) = block.graph.rebuild(8) {
            if !fixed {
                stats.outcome.iterations = true;
            }
        } else {
            stats.outcome.node_capacity = true;
            return finalize(block, stats);
        }
        stats.iterations = round + 1;
        if !progress {
            // A full node arena means the search could not extend
            // even though it looks quiescent: rule applications and
            // folds needing new nodes failed to build them.
            if block.graph.node_count() >= block.graph.capacity() {
                stats.outcome.node_capacity = true;
            }
            return finalize(block, stats);
        }
    }
    stats.outcome.iterations = true;
    finalize(block, stats)
}

/// Folds constants: for every class without a decided constant whose
/// operation nodes have all-constant children, adds the evaluated
/// constant node to the class. Returns whether anything folded.
fn fold_constants(block: &mut BlockGraph, stats: &mut SaturationStats) -> bool {
    let mut folded = false;
    let mut node_index = 0;
    while node_index < block.graph.node_count() {
        let node = block.graph.node(node_index);
        let Symbol::Op {
            opcode, flag, kind, ..
        } = node.symbol()
        else {
            node_index += 1;
            continue;
        };
        let class = block.graph.find(node.class());
        if matches!(
            block.graph.class_constant(class),
            Some(ConstValue::Known(_))
        ) {
            node_index += 1;
            continue;
        }
        let Some(outcome) = block.graph.eval_node(&node) else {
            node_index += 1;
            continue;
        };
        // Choose the folded bits: the result bits for result
        // projections, the flag bits for flag projections.
        let (const_kind, bits) = if *flag {
            let Some(flag_value) = outcome.flag else {
                node_index += 1;
                continue;
            };
            (TypeKind::Bool, u64::from(flag_value))
        } else {
            (*kind, outcome.result)
        };
        let _ = opcode;
        let added = block.graph.add_node(
            Symbol::Const {
                kind: const_kind,
                bits,
            },
            &[],
        );
        if let Ok((_, const_class)) = added {
            let _ = block.graph.union(class, const_class);
            block.graph.note_constant(class, bits);
            stats.record_fold();
            folded = true;
        } else {
            // Capacity exhausted: folding stops; saturation reports it
            // through its own budget handling.
            break;
        }
        node_index += 1;
    }
    folded
}

/// Applies one rule to one node, if it matches. Returns whether the
/// rule fired.
fn apply_rule_once(
    block: &mut BlockGraph,
    rule: &Rule,
    node: Node,
    stats: &mut SaturationStats,
) -> bool {
    let Pat::Node {
        opcode,
        proj,
        operands,
    } = &rule.left
    else {
        // Variable-rooted rules do not exist in this catalog.
        return false;
    };
    let Symbol::Op {
        opcode: node_opcode,
        flag,
        kind,
    } = node.symbol()
    else {
        return false;
    };
    if *opcode != *node_opcode || (*proj == Proj::Flag) != *flag {
        return false;
    }
    if !rule.kind_applies(*kind) {
        return false;
    }
    let mut bindings: [Option<ClassId>; 4] = [None; 4];
    let children = node.children();
    if operands.len() != children.len() {
        return false;
    }
    for (pattern, child) in operands.iter().zip(children.iter()) {
        let class = block.graph.find(*child);
        if !match_operand(block, pattern, class, *kind, &mut bindings) {
            return false;
        }
    }
    let Some(built) = build_pattern(block, &rule.right, *kind, &bindings) else {
        return false;
    };
    let root = block.graph.find(node.class());
    let built = block.graph.find(built);
    if root == built {
        // The rule's right side already lives in this class: the
        // union would change nothing, so this is not an application.
        // Recording it would keep `progress` true forever, burn the
        // iteration budget on rescans, and misreport the search.
        return false;
    }
    if block.graph.union(root, built).is_err() {
        return false;
    }
    stats.record(rule.name);
    true
}

/// Matches one operand pattern against a class.
fn match_operand(
    block: &BlockGraph,
    pattern: &Pat,
    class: ClassId,
    kind: TypeKind,
    bindings: &mut [Option<ClassId>; 4],
) -> bool {
    match pattern {
        Pat::Var(index) => {
            let slot = &mut bindings[usize::from(*index)];
            match *slot {
                None => {
                    *slot = Some(class);
                    true
                }
                Some(existing) => existing == class,
            }
        }
        Pat::Zero => constant_is(block, class, 0),
        Pat::One => constant_is(block, class, 1),
        Pat::Ones => constant_is(block, class, EGraph::kind_mask(kind)),
        Pat::Bool(value) => constant_is(block, class, u64::from(*value)),
        Pat::Node { .. } => {
            // Sub-patterns match any member node of the class.
            let mut matched = false;
            block.graph.for_each_node(|_, candidate| {
                if matched || block.graph.canonical(candidate.class()) != class {
                    return;
                }
                matched = subpattern_matches(block, pattern, candidate, kind, bindings);
            });
            matched
        }
    }
}

/// Whether a class's decided constant equals `bits`.
fn constant_is(block: &BlockGraph, class: ClassId, bits: u64) -> bool {
    matches!(
        block.graph.class_constant(class),
        Some(ConstValue::Known(value)) if value == bits
    )
}

/// Matches a nested node pattern against one member node.
fn subpattern_matches(
    block: &BlockGraph,
    pattern: &Pat,
    node: &Node,
    kind: TypeKind,
    bindings: &mut [Option<ClassId>; 4],
) -> bool {
    let Pat::Node {
        opcode,
        proj,
        operands,
    } = pattern
    else {
        return false;
    };
    let Symbol::Op {
        opcode: node_opcode,
        flag,
        kind: node_kind,
    } = node.symbol()
    else {
        return false;
    };
    if *opcode != *node_opcode || (*proj == Proj::Flag) != *flag || *node_kind != kind {
        return false;
    }
    let children = node.children();
    if operands.len() != children.len() {
        return false;
    }
    for (operand, child) in operands.iter().zip(children.iter()) {
        let class = block.graph.canonical(*child);
        if !match_operand(block, operand, class, kind, bindings) {
            return false;
        }
    }
    true
}

/// Builds the replacement pattern's root class.
fn build_pattern(
    block: &mut BlockGraph,
    pattern: &Pat,
    kind: TypeKind,
    bindings: &[Option<ClassId>; 4],
) -> Option<ClassId> {
    match pattern {
        Pat::Var(index) => bindings[usize::from(*index)],
        Pat::Zero => add_const(block, kind, 0),
        Pat::One => add_const(block, kind, 1),
        Pat::Ones => add_const(block, kind, EGraph::kind_mask(kind)),
        Pat::Bool(value) => add_const(block, TypeKind::Bool, u64::from(*value)),
        Pat::Node {
            opcode,
            proj,
            operands,
        } => {
            let mut children = [ClassId(0); 3];
            if operands.len() > children.len() {
                return None;
            }
            for (index, operand) in operands.iter().enumerate() {
                children[index] = build_pattern(block, operand, kind, bindings)?;
            }
            let (_, class) = block
                .graph
                .add_node(
                    Symbol::Op {
                        opcode: *opcode,
                        flag: *proj == Proj::Flag,
                        kind,
                    },
                    &children[..operands.len()],
                )
                .ok()?;
            Some(block.graph.find(class))
        }
    }
}

fn add_const(block: &mut BlockGraph, kind: TypeKind, bits: u64) -> Option<ClassId> {
    let (_, class) = block
        .graph
        .add_node(Symbol::Const { kind, bits }, &[])
        .ok()?;
    Some(block.graph.find(class))
}

fn finalize(block: &BlockGraph, mut stats: SaturationStats) -> SaturationStats {
    stats.nodes = block.graph.node_count();
    stats.classes = block.graph.class_count();
    stats
}
