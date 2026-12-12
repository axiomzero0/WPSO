//! Function and module rebuild from saturated block e-graphs.
//!
//! # How It Works
//!
//! [`rebuild_module`] processes every non-extern function block by
//! block:
//!
//! 1. Build and saturate the block's e-graph with the rule catalog
//!    under the job's budgets. A block whose graph exceeds the node
//!    budget is emitted unchanged (its definitions keep their
//!    original ids and the map records identities), so budget
//!    exhaustion degrades to the baseline, never to invalid output.
//! 2. Walk the block's instructions. Pinned and opaque instructions
//!    are emitted in their original order with operands remapped: a
//!    pure value defined in the block is replaced by the least-cost
//!    materialization of its e-class, emitted immediately before the
//!    first instruction that needs it; every other value is remapped
//!    through the function-wide `value_map`. A pinned instruction's
//!    own result receives a fresh id recorded in the map.
//! 3. Pure values that are live out of the block are materialized
//!    before the terminator, in ascending original id order.
//! 4. The terminator is emitted with remapped operands. A
//!    `cond_branch` whose condition class is a decided constant is
//!    folded to `branch` of the taken edge (the block-level verified
//!    rule `control.cond_branch_constant`), after materializing the
//!    condition when it is still live out.
//!
//! Checked operations materialize as one instruction defining both
//! the wrapped result and the trap flag, and the panic protocol
//! constrains where: the flag's only legitimate consumer is the
//! block terminator's `cond_branch`, and the verifier requires the
//! checked site to sit immediately before it. The rebuild honors
//! this by emitting a block's checked site exactly once, at the
//! terminator: the flag projection materializes the site there, and
//! the result projection either resolves to that same site's result
//! or, when the trap flag is a decided non-trap constant (the site
//! folded away), materializes as the unchecked counterpart opcode
//! (the block-level verified rule `checked.result_unchecked`). A
//! result projection that cannot resolve either way fails its
//! materialization, the rebuilt module fails the gate, and the
//! baseline is kept.
//!
//! Rebuilt instructions reuse the original value ids of the
//! instructions they materialize (pinned results keep theirs, an
//! extracted e-node carries the id of the instruction it was built
//! from, and only rule-created shapes take fresh ids), so a rebuilt
//! block keeps the numbering its input already had and a second
//! pass over an optimized module is stable.
//!
//! # Why It Works
//!
//! Pinned instructions keep their order, so memory and environment
//! behavior is unchanged. Pure values are recomputed from e-class
//! representatives that saturation proved equivalent, and unused pure
//! values are simply not materialized, which is sound because pure
//! opcodes have no observable effect. The output module is
//! re-verified and differentially validated by the acceptance gate
//! before it can replace the baseline.
//!
//! # Determinism
//!
//! Materialization follows deterministic extraction (least cost,
//! lowest node id), emits in first-need order, and assigns fresh
//! value ids from one function-wide counter, so the rebuilt function
//! is a pure function of the input and the catalog.
//!
//! # Memory Management
//!
//! The rebuild is a cold, one-shot pass per function and may
//! allocate; the saturation inside it does not.

use std::collections::{BTreeMap, BTreeSet};

use wpso_core::config::JobConfig;
use wpso_tir::model::{
    Block, Function, Instruction, Module, Opcode, TirType, TypeId, TypeKind, ValueDef, ValueId,
};

use crate::egraph::{ClassId, ConstValue, EGraph, Node, NodeId, Symbol};
use crate::extract::Extractor;
use crate::saturation::{SaturationStats, build_block_graph, saturate};

/// Statistics of one rebuilt function.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct FunctionReport {
    /// Per-block saturation statistics, in block order.
    pub block_stats: Vec<SaturationStats>,
    /// Branch folds applied (`control.cond_branch_constant`).
    pub branch_folds: usize,
    /// Checked result projections materialized as their unchecked
    /// counterparts (`checked.result_unchecked`).
    pub checked_unwraps: usize,
}

/// The block-level verified rules applied by the rebuild; the
/// acceptance gate admits these names in addition to the catalog.
pub const BLOCK_LEVEL_RULES: [&str; 2] =
    ["control.cond_branch_constant", "checked.result_unchecked"];

/// One rebuilt function: the new body plus the old-to-new value map
/// and the type/definition tables the module assembly needs.
pub struct RebuiltFunction {
    /// The rebuilt function.
    pub function: Function,
    /// Original value id to rebuilt value id.
    pub value_map: BTreeMap<ValueId, ValueId>,
    /// Saturation statistics per block.
    pub report: FunctionReport,
    /// Type table entries this function added beyond the module's.
    pub new_types: Vec<TirType>,
    /// The type of every definition the rebuilt body emits, by value
    /// id; parameters included.
    pub definitions: BTreeMap<ValueId, TypeId>,
    /// The next fresh value id after this function's rebuild; callers
    /// continuing with further functions must thread this value so
    /// module-wide value ids stay unique.
    pub next_id: u32,
}

/// Rebuilds one function under the job configuration. Blocks are
/// processed in id order; parameters map to themselves.
///
/// # Panics
///
/// Panics when a module table index does not fit the u32 id space;
/// the module's own tables bound it.
#[must_use]
pub fn rebuild_function(
    module: &Module,
    function_index: u32,
    config: &JobConfig,
    rules: &[wpso_rules::pattern::Rule],
    id_start: u32,
) -> RebuiltFunction {
    let function = &module.functions[function_index as usize];
    // The max id scans the whole table (values need not be sorted);
    // a saturated max leaves no free fresh id, so every fresh id
    // collides and the structural verifier rejects the output -
    // fail closed rather than wrapping the id space.
    let max_id = module.values.iter().map(|(v, _, _)| v.0).max();
    let mut next_id = id_start.max(max_id.map_or(1, |max| max.saturating_add(1)));
    let mut value_map: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    for param in &function.params {
        value_map.insert(param.value, param.value);
    }
    let mut new_types: Vec<TirType> = Vec::new();
    let mut type_reverse = type_reverse_of(module);
    let mut definitions: BTreeMap<ValueId, TypeId> = BTreeMap::new();
    for param in &function.params {
        definitions.insert(param.value, param.ty);
    }
    let live_out = live_out_sets(module, function_index);
    let mut report = FunctionReport::default();
    let mut new_blocks: Vec<Block> = Vec::with_capacity(function.blocks.len());

    for block in &function.blocks {
        let pure_defs = pure_definitions(block);
        let built = build_block_graph(
            &block.instructions,
            &|value| {
                module
                    .value_type(value)
                    .map(|t| module.types[t.0 as usize].kind)
            },
            config.budgets.max_nodes_per_block,
        );
        let Ok(mut block_graph) = built else {
            // Budget degradation: emit the block unchanged in
            // shape and results, with operands remapped through
            // the function map so values other blocks
            // redefined stay consistent, and no statistics.
            new_blocks.push(degraded_block(
                module,
                block,
                &mut value_map,
                &mut definitions,
            ));
            report.block_stats.push(SaturationStats::default());
            continue;
        };
        let stats = saturate(
            &mut block_graph,
            rules,
            config.budgets.max_rule_applications_per_block,
            config.budgets.max_iterations_per_block,
        );
        report.block_stats.push(stats);

        let mut instructions: Vec<Instruction> = Vec::new();
        {
            let mut rebuilder = BlockRebuilder {
                module,
                graph: &block_graph.graph,
                value_class: &block_graph.value_class,
                node_origin: &block_graph.node_origin,
                checked_flags: &block_graph.checked_flags,
                pure_defs: &pure_defs,
                live_out: &live_out[block.id.0 as usize],
                value_map: &mut value_map,
                instructions: &mut instructions,
                extractor: Extractor::new(&block_graph.graph, config.weights.clone()),
                materialized: BTreeMap::new(),
                node_results: BTreeMap::new(),
                checked_results: BTreeMap::new(),
                site: None,
                checked_unwraps: 0,
                next_id: &mut next_id,
                base_types: u32::try_from(module.types.len())
                    .expect("bounded by the module type table"),
                new_types: &mut new_types,
                type_reverse: &mut type_reverse,
                definitions: &mut definitions,
                branch_folds: 0,
            };
            rebuilder.run(block);
            report.branch_folds += rebuilder.branch_folds;
            report.checked_unwraps += rebuilder.checked_unwraps;
        }
        new_blocks.push(Block {
            id: block.id,
            instructions,
        });
    }

    RebuiltFunction {
        function: Function {
            name_id: function.name_id,
            params: function.params.clone(),
            return_type: function.return_type,
            blocks: new_blocks,
            effects_mask: function.effects_mask,
            is_extern: function.is_extern,
            is_exported: function.is_exported,
        },
        value_map,
        report,
        new_types,
        definitions,
        next_id,
    }
}

/// Emits a block the budget skipped unchanged in shape and results:
/// every definition maps to itself, and operands remap through the
/// function-wide value map so values other blocks redefined stay
/// consistent.
fn degraded_block(
    module: &Module,
    block: &Block,
    value_map: &mut BTreeMap<ValueId, ValueId>,
    definitions: &mut BTreeMap<ValueId, TypeId>,
) -> Block {
    for instruction in &block.instructions {
        if let Some(result) = instruction.result {
            value_map.insert(result, result);
            if let Some(ty) = module.value_type(result) {
                definitions.insert(result, ty);
            }
        }
        if let Some(aux) = instruction.aux {
            value_map.insert(aux, aux);
            if let Some(ty) = module.value_type(aux) {
                definitions.insert(aux, ty);
            }
        }
    }
    let mut instructions: Vec<Instruction> = Vec::with_capacity(block.instructions.len());
    for instruction in &block.instructions {
        let mut rebuilt = instruction.clone();
        remap_operands_static(value_map, &mut rebuilt);
        instructions.push(rebuilt);
    }
    Block {
        id: block.id,
        instructions,
    }
}

/// A reverse map of the module's type table, seeding the rebuild's
/// type interning so existing entries are reused.
fn type_reverse_of(module: &Module) -> BTreeMap<TirType, TypeId> {
    module
        .types
        .iter()
        .enumerate()
        .map(|(index, ty)| {
            (
                *ty,
                TypeId(u32::try_from(index).expect("bounded by the module type table")),
            )
        })
        .collect()
}

/// The panic-protocol site of one block: the checked instruction
/// whose aux flag the terminator's `cond_branch` consumes.
struct CheckedSite {
    /// The original result value of the checked instruction.
    result: ValueId,
    /// The original trap-flag value the terminator consumes.
    flag: ValueId,
}

/// Finds a block's checked site: the protocol guarantees the
/// checked instruction sits immediately before the terminator
/// `cond_branch` that consumes its aux flag.
fn checked_site_of(block: &Block) -> Option<CheckedSite> {
    let body_len = block.instructions.len().checked_sub(1)?;
    if body_len == 0 {
        return None;
    }
    let site = &block.instructions[body_len - 1];
    let terminator = block.instructions.last()?;
    if terminator.opcode != Opcode::CondBranch {
        return None;
    }
    let condition = terminator.lhs?;
    if !site.aux_defines_checked() || site.aux != Some(condition) {
        return None;
    }
    Some(CheckedSite {
        result: site.result?,
        flag: condition,
    })
}

/// The value-equal unchecked counterpart of a checked opcode: the
/// evaluator defines the checked result as the wrapped arithmetic
/// result and the trap as the flag, so whenever the flag is a
/// decided non-trap constant the result projection equals this
/// opcode's result (block rule `checked.result_unchecked`).
/// Checked div and rem have no counterpart: TIR's plain div and rem
/// are the trapping forms (the evaluator declines to evaluate them),
/// so their result projections fail closed instead.
fn unchecked_of(opcode: Opcode) -> Option<Opcode> {
    match opcode {
        Opcode::CheckedAdd => Some(Opcode::WrappingAdd),
        Opcode::CheckedSub => Some(Opcode::WrappingSub),
        Opcode::CheckedMul => Some(Opcode::WrappingMul),
        Opcode::CheckedShl => Some(Opcode::WrappingShl),
        Opcode::CheckedShr => Some(Opcode::WrappingShr),
        _ => None,
    }
}

/// Remaps an instruction's operands through a value map with
/// identity fallback; used by the budget-degradation path, which
/// keeps a block's original shape and results.
fn remap_operands_static(value_map: &BTreeMap<ValueId, ValueId>, instruction: &mut Instruction) {
    if let Some(value) = instruction.lhs {
        instruction.lhs = value_map.get(&value).copied().or(Some(value));
    }
    if let Some(value) = instruction.rhs {
        instruction.rhs = value_map.get(&value).copied().or(Some(value));
    }
    if let Some(value) = instruction.select_false {
        instruction.select_false = value_map.get(&value).copied().or(Some(value));
    }
    for arg in &mut instruction.args {
        *arg = value_map.get(arg).copied().unwrap_or(*arg);
    }
}

/// The per-block rebuild state machine.
struct BlockRebuilder<'a> {
    module: &'a Module,
    graph: &'a EGraph,
    value_class: &'a BTreeMap<ValueId, ClassId>,
    node_origin: &'a BTreeMap<NodeId, ValueId>,
    checked_flags: &'a BTreeMap<ValueId, ClassId>,
    pure_defs: &'a BTreeSet<ValueId>,
    live_out: &'a BTreeSet<ValueId>,
    value_map: &'a mut BTreeMap<ValueId, ValueId>,
    instructions: &'a mut Vec<Instruction>,
    extractor: Extractor<'a>,
    materialized: BTreeMap<ClassId, ValueId>,
    node_results: BTreeMap<NodeId, (ValueId, Option<ValueId>)>,
    /// Emitted checked sites: aux value id to result value id.
    checked_results: BTreeMap<ValueId, ValueId>,
    /// This block's panic-protocol site, if its terminator
    /// consumes a checked flag.
    site: Option<CheckedSite>,
    /// Checked result projections materialized as unchecked
    /// counterparts this block.
    checked_unwraps: usize,
    next_id: &'a mut u32,
    base_types: u32,
    new_types: &'a mut Vec<TirType>,
    type_reverse: &'a mut BTreeMap<TirType, TypeId>,
    definitions: &'a mut BTreeMap<ValueId, TypeId>,
    branch_folds: usize,
}

impl BlockRebuilder<'_> {
    /// Rebuilds one block: emits pinned instructions in order,
    /// materializes live-out pure values, then the terminator.
    fn run(&mut self, block: &Block) {
        let has_terminator = !block.instructions.is_empty();
        let body_len = block.instructions.len().saturating_sub(1);
        self.site = checked_site_of(block);
        // A site whose flag class carries a decided constant folds
        // the terminator away (see `emit_terminator`), so the site
        // is not emitted and its result materializes like any other
        // pure value; a surviving site's projections are emitted at
        // the terminator instead.
        let site_folds = self.site.as_ref().is_some_and(|site| {
            self.value_class
                .get(&site.flag)
                .and_then(|class| self.graph.class_constant(self.graph.canonical(*class)))
                .is_some_and(|value| matches!(value, ConstValue::Known(_)))
        });
        for instruction in &block.instructions[..body_len] {
            match classify(instruction.opcode) {
                Class::Pure => {}
                Class::Opaque | Class::Pinned => self.emit_pinned(instruction),
            }
        }
        // Live-out pure values, ascending original id.
        for value in self.live_out.iter().copied().collect::<Vec<_>>() {
            if !self.pure_defs.contains(&value) {
                continue;
            }
            if !site_folds
                && self
                    .site
                    .as_ref()
                    .is_some_and(|site| value == site.result || value == site.flag)
            {
                continue;
            }
            self.remap(Some(value));
        }
        if has_terminator {
            self.emit_terminator(&block.instructions[body_len]);
        }
    }

    /// Emits one pinned or opaque instruction with remapped
    /// operands; the result keeps its original value id, so pinned
    /// positions stay stable across runs.
    fn emit_pinned(&mut self, instruction: &Instruction) {
        let mut rebuilt = instruction.clone();
        if let Some(result) = instruction.result {
            let ty = module_type_of(self.module, result);
            self.definitions.insert(result, ty);
            self.value_map.insert(result, result);
        }
        self.remap_operands(&mut rebuilt);
        self.instructions.push(rebuilt);
    }

    /// Emits the terminator, folding a constant-condition
    /// `cond_branch` to the taken edge.
    fn emit_terminator(&mut self, terminator: &Instruction) {
        if terminator.opcode == Opcode::CondBranch
            && let Some(condition) = terminator.lhs
        {
            let constant = self
                .value_class
                .get(&condition)
                .and_then(|class| self.graph.class_constant(self.graph.canonical(*class)));
            if let Some(ConstValue::Known(bits)) = constant {
                if self.live_out.contains(&condition) {
                    self.remap(Some(condition));
                }
                let taken = if bits & 1 == 1 {
                    terminator.target
                } else {
                    terminator.false_target
                };
                let mut folded = Instruction::new(Opcode::Branch);
                folded.target = taken;
                self.instructions.push(folded);
                self.branch_folds += 1;
                return;
            }
        }
        let mut rebuilt = terminator.clone();
        self.remap_operands(&mut rebuilt);
        // A surviving checked site defines its result at the site
        // instruction the condition remap just emitted; record the
        // original result's mapping through the site's aux.
        let site_result = self.site.as_ref().map(|site| site.result);
        if let (Some(old_result), Some(new_aux)) = (site_result, rebuilt.lhs)
            && let Some(new_result) = self.checked_results.get(&new_aux)
        {
            let new_result = *new_result;
            self.value_map.insert(old_result, new_result);
        }
        self.instructions.push(rebuilt);
    }

    /// Remaps one operand: materializes pure block-local definitions
    /// on demand, maps everything else through the function map.
    fn remap(&mut self, value: Option<ValueId>) -> Option<ValueId> {
        let value = value?;
        if self.pure_defs.contains(&value)
            && let Some(class) = self.value_class.get(&value).copied()
            && let Some(new) = self.materialize_class(class)
        {
            self.value_map.insert(value, new);
            return Some(new);
        }
        self.value_map.get(&value).copied().or(Some(value))
    }

    /// Remaps the operands of one emitted instruction in place,
    /// appending pure materializations before it.
    fn remap_operands(&mut self, instruction: &mut Instruction) {
        instruction.lhs = self.remap(instruction.lhs);
        instruction.rhs = self.remap(instruction.rhs);
        instruction.select_false = self.remap(instruction.select_false);
        let args = instruction.args.clone();
        instruction.args.clear();
        for arg in args {
            if let Some(remapped) = self.remap(Some(arg)) {
                instruction.args.push(remapped);
            }
        }
    }

    /// Materializes a class's least-cost representative into the
    /// block and returns its value id. The wanted projection is the
    /// chosen node's own: a class holding the trap-flag projection of
    /// a checked operation (an aux class) materializes its flag value,
    /// which is what its consumers observe.
    ///
    /// A checked result projection never emits a checked
    /// instruction: the panic protocol seats the site at the block
    /// terminator, so the result resolves either to the emitted
    /// site's result (through the value map) or, when the trap flag
    /// is a decided non-trap constant and the site folded,
    /// materializes as the unchecked counterpart opcode (the
    /// block-level rule `checked.result_unchecked`). Any other
    /// case fails the materialization, which fails the gate closed.
    fn materialize_class(&mut self, class: ClassId) -> Option<ValueId> {
        let class = self.graph.canonical(class);
        if let Some(existing) = self.materialized.get(&class) {
            return Some(*existing);
        }
        // A class with a decided constant materializes one of its
        // constant members regardless of the configured weights: the
        // class's value is that constant, and a constant member is
        // always the safe representative (a checked flag class that
        // folded must never emit its site mid-block, whatever the
        // weights say).
        if matches!(self.graph.class_constant(class), Some(ConstValue::Known(_))) {
            for index in 0..self.graph.node_count() {
                let node = self.graph.node(index);
                if self.graph.canonical(node.class()) != class {
                    continue;
                }
                if matches!(node.symbol(), Symbol::Const { .. } | Symbol::ConstBool(_)) {
                    let node_index = NodeId(u32::try_from(index).ok()?);
                    let result = self.materialize_node(node_index, &node, false)?;
                    self.materialized.insert(class, result);
                    return Some(result);
                }
            }
        }
        let node_index = self.extractor.best_node(class)?;
        let node = self.graph.node(node_index.0 as usize);
        if let Symbol::Op {
            opcode,
            flag: false,
            ..
        } = node.symbol()
            && is_checked_opcode(*opcode)
        {
            let origin = self.node_origin.get(&node_index).copied();
            let never_traps = origin
                .and_then(|result_value| self.checked_flags.get(&result_value).copied())
                .and_then(|flag_class| self.graph.class_constant(self.graph.canonical(flag_class)))
                .is_some_and(|value| matches!(value, ConstValue::Known(0)));
            if !never_traps {
                return None;
            }
            let result = self.materialize_unchecked(node_index, &node)?;
            self.materialized.insert(class, result);
            return Some(result);
        }
        let want_flag = matches!(node.symbol(), Symbol::Op { flag: true, .. });
        let result = self.materialize_node(node_index, &node, want_flag)?;
        self.materialized.insert(class, result);
        Some(result)
    }

    /// Materializes one node; `flag` selects the trap-flag projection
    /// of a checked node.
    fn materialize_node(&mut self, node_index: NodeId, node: &Node, flag: bool) -> Option<ValueId> {
        if let Some((result, flag_value)) = self.node_results.get(&node_index) {
            return if flag { *flag_value } else { Some(*result) };
        }
        match *node.symbol() {
            Symbol::Leaf(value) => self.value_map.get(&value).copied().or(Some(value)),
            Symbol::Const { kind, bits } => {
                let ty = self.intern_kind(kind);
                let mut instruction = const_instruction(kind, bits);
                let result = self.origin_id(node_index);
                instruction.result = Some(result);
                self.instructions.push(instruction);
                self.definitions.insert(result, ty);
                Some(result)
            }
            Symbol::ConstBool(value) => {
                let ty = self.intern_kind(TypeKind::Bool);
                let mut instruction = Instruction::new(Opcode::ConstBool);
                instruction.const_bits = u64::from(value);
                let result = self.origin_id(node_index);
                instruction.result = Some(result);
                self.instructions.push(instruction);
                self.definitions.insert(result, ty);
                Some(result)
            }
            Symbol::Op {
                opcode,
                flag: op_flag,
                kind,
            } => {
                let mut children: Vec<ValueId> = Vec::with_capacity(node.children().len());
                for child in node.children() {
                    let child_class = self.graph.canonical(*child);
                    children.push(self.materialize_class(child_class)?);
                }
                let result_kind = if defines_bool_result(opcode) {
                    TypeKind::Bool
                } else {
                    kind
                };
                let ty = self.intern_kind(result_kind);
                // The emitted result keeps the original value id when
                // the node came from an instruction; a checked node's
                // id is the flag projection's origin, so a surviving
                // site's result takes the site's original result id
                // instead and everything else takes a fresh one.
                let result = if is_checked_opcode(opcode) {
                    match self.site.as_ref() {
                        Some(site) if self.node_origin.get(&node_index) == Some(&site.flag) => {
                            site.result
                        }
                        _ => {
                            let fresh = ValueId(*self.next_id);
                            *self.next_id += 1;
                            fresh
                        }
                    }
                } else {
                    self.origin_id(node_index)
                };
                let mut instruction = Instruction::new(opcode);
                instruction.result = Some(result);
                match children.len() {
                    1 => instruction.lhs = Some(children[0]),
                    2 => {
                        instruction.lhs = Some(children[0]);
                        instruction.rhs = Some(children[1]);
                    }
                    _ => {
                        instruction.lhs = Some(children[0]);
                        instruction.rhs = Some(children[1]);
                        instruction.select_false = Some(children[2]);
                    }
                }
                let mut flag_value = None;
                if is_checked_opcode(opcode) {
                    let aux = self.origin_id(node_index);
                    instruction.aux = Some(aux);
                    flag_value = Some(aux);
                    self.checked_results.insert(aux, result);
                }
                let _ = op_flag;
                let instruction = instruction;
                self.instructions.push(instruction);
                self.definitions.insert(result, ty);
                if let Some(aux) = flag_value {
                    let bool_ty = self.intern_kind(TypeKind::Bool);
                    self.definitions.insert(aux, bool_ty);
                }
                self.node_results.insert(node_index, (result, flag_value));
                if flag { flag_value } else { Some(result) }
            }
        }
    }

    /// Materializes a checked result projection as its unchecked
    /// counterpart (the block-level rule
    /// `checked.result_unchecked`): with the trap flag a decided
    /// non-trap constant, the checked result equals the wrapped
    /// arithmetic result by the evaluator's definition. The
    /// emission keeps the projection's original value id when it
    /// has one.
    fn materialize_unchecked(&mut self, node_index: NodeId, node: &Node) -> Option<ValueId> {
        let Symbol::Op { opcode, kind, .. } = node.symbol() else {
            return None;
        };
        let unchecked = unchecked_of(*opcode)?;
        let mut children: Vec<ValueId> = Vec::with_capacity(node.children().len());
        for child in node.children() {
            let child_class = self.graph.canonical(*child);
            children.push(self.materialize_class(child_class)?);
        }
        let result_kind = if defines_bool_result(unchecked) {
            TypeKind::Bool
        } else {
            *kind
        };
        let ty = self.intern_kind(result_kind);
        let result = self.origin_id(node_index);
        let mut instruction = Instruction::new(unchecked);
        instruction.result = Some(result);
        match children.len() {
            1 => instruction.lhs = Some(children[0]),
            2 => {
                instruction.lhs = Some(children[0]);
                instruction.rhs = Some(children[1]);
            }
            _ => {
                instruction.lhs = Some(children[0]);
                instruction.rhs = Some(children[1]);
                instruction.select_false = Some(children[2]);
            }
        }
        self.instructions.push(instruction);
        self.definitions.insert(result, ty);
        self.node_results.insert(node_index, (result, None));
        self.checked_unwraps += 1;
        Some(result)
    }

    /// The value id an emitted node's result takes: the original id
    /// when the node was built from an instruction, a fresh id
    /// otherwise.
    fn origin_id(&mut self, node_index: NodeId) -> ValueId {
        if let Some(origin) = self.node_origin.get(&node_index) {
            return *origin;
        }
        let fresh = ValueId(*self.next_id);
        *self.next_id += 1;
        fresh
    }

    /// Interns a scalar kind into the rebuild's type table.
    fn intern_kind(&mut self, kind: TypeKind) -> TypeId {
        let ty = TirType {
            kind,
            name_id: 0,
            array_length: 0,
            element: None,
        };
        if let Some(existing) = self.type_reverse.get(&ty) {
            return *existing;
        }
        // Only the closed set of TypeKind variants interns, so the
        // added count stays tiny next to the module's table.
        let id = TypeId(
            self.base_types
                + u32::try_from(self.new_types.len()).expect("bounded by the TypeKind variants"),
        );
        self.new_types.push(ty);
        self.type_reverse.insert(ty, id);
        id
    }
}

use wpso_core::effect::{Class, classify};

/// Whether an opcode's result is bool (comparisons and logicals).
fn defines_bool_result(opcode: Opcode) -> bool {
    matches!(
        opcode,
        Opcode::CmpEq
            | Opcode::CmpNe
            | Opcode::CmpLt
            | Opcode::CmpLe
            | Opcode::CmpGt
            | Opcode::CmpGe
            | Opcode::LogicalAnd
            | Opcode::LogicalOr
            | Opcode::LogicalNot
    )
}

/// Whether an opcode is a checked operation.
fn is_checked_opcode(opcode: Opcode) -> bool {
    matches!(
        opcode,
        Opcode::CheckedAdd
            | Opcode::CheckedSub
            | Opcode::CheckedMul
            | Opcode::CheckedDiv
            | Opcode::CheckedRem
            | Opcode::CheckedShl
            | Opcode::CheckedShr
    )
}

/// Builds a constant instruction for a kind and bit pattern.
fn const_instruction(kind: TypeKind, bits: u64) -> Instruction {
    let mut instruction = Instruction::new(match kind {
        TypeKind::Bool => Opcode::ConstBool,
        TypeKind::F32 | TypeKind::F64 => Opcode::ConstFloat,
        TypeKind::Char => Opcode::ConstChar,
        _ => Opcode::ConstInt,
    });
    instruction.const_bits = bits;
    instruction
}

/// The recorded type of a value in the module.
fn module_type_of(module: &Module, value: ValueId) -> TypeId {
    module.value_type(value).unwrap_or(TypeId(0))
}

/// The pure values a block defines (results and trap flags).
fn pure_definitions(block: &Block) -> BTreeSet<ValueId> {
    let mut set = BTreeSet::new();
    for instruction in &block.instructions {
        if matches!(classify(instruction.opcode), Class::Pure) {
            if let Some(result) = instruction.result {
                set.insert(result);
            }
            if let Some(aux) = instruction.aux {
                set.insert(aux);
            }
        }
    }
    set
}

/// The values defined in one block and used in another.
fn live_out_sets(module: &Module, function_index: u32) -> Vec<BTreeSet<ValueId>> {
    let function = &module.functions[function_index as usize];
    let mut sets: Vec<BTreeSet<ValueId>> = vec![BTreeSet::new(); function.blocks.len()];
    for block in &function.blocks {
        for instruction in &block.instructions {
            for used in uses(instruction) {
                if let Some((_, def)) = module.value_def(used) {
                    let def_block = match def {
                        ValueDef::Param { .. } => None,
                        ValueDef::Instr { block, .. } | ValueDef::Aux { block, .. } => {
                            Some(block.0)
                        }
                    };
                    if let Some(def_block) = def_block
                        && def_block != block.id.0
                    {
                        sets[def_block as usize].insert(used);
                    }
                }
            }
        }
    }
    sets
}

/// Every value an instruction uses as an operand.
fn uses(instruction: &Instruction) -> Vec<ValueId> {
    let mut uses = Vec::with_capacity(8);
    if let Some(v) = instruction.lhs {
        uses.push(v);
    }
    if let Some(v) = instruction.rhs {
        uses.push(v);
    }
    if let Some(v) = instruction.select_false {
        uses.push(v);
    }
    uses.extend(instruction.args.iter().copied());
    uses
}

/// The result of [`rebuild_module`].
pub struct RebuiltModule {
    /// The rebuilt module: same names, structs, and extern
    /// declarations; optimized function bodies.
    pub module: Module,
    /// Per-function reports, in function order.
    pub function_reports: Vec<FunctionReport>,
    /// Old-to-new value maps per function.
    pub value_maps: Vec<BTreeMap<ValueId, ValueId>>,
}

/// Rebuilds every non-extern function of the module under the job
/// configuration and assembles the output module with a fresh
/// definition table.
///
/// # Panics
///
/// Panics when a module table index does not fit the u32 id space;
/// the module's own tables bound it.
#[must_use]
pub fn rebuild_module(module: &Module, config: &JobConfig) -> RebuiltModule {
    let rules = wpso_rules::catalog::catalog();
    let mut functions: Vec<Function> = Vec::with_capacity(module.functions.len());
    let mut function_reports = Vec::new();
    let mut value_maps = Vec::new();
    let mut type_table: Vec<TirType> = module.types.clone();
    let mut all_definitions: Vec<BTreeMap<ValueId, TypeId>> =
        vec![BTreeMap::new(); module.functions.len()];

    let mut next_id: u32 = module
        .values
        .iter()
        .map(|(v, _, _)| v.0)
        .max()
        .map_or(1, |max| max.saturating_add(1));
    for (function_index, function) in module.functions.iter().enumerate() {
        if function.is_extern {
            functions.push(function.clone());
            function_reports.push(FunctionReport::default());
            value_maps.push(BTreeMap::new());
            all_definitions[function_index] = extern_definitions(module, function);
            continue;
        }
        let function_id =
            u32::try_from(function_index).expect("bounded by the module function table");
        let rebuilt = rebuild_function(module, function_id, config, &rules, next_id);
        type_table.extend_from_slice(&rebuilt.new_types);
        functions.push(rebuilt.function);
        function_reports.push(rebuilt.report);
        value_maps.push(rebuilt.value_map);
        all_definitions[function_index] = rebuilt.definitions;
        next_id = rebuilt.next_id;
    }

    // Assemble the definition table from the rebuilt functions.
    let mut values: Vec<(ValueId, TypeId, ValueDef)> = Vec::new();
    for (function_index, function) in functions.iter().enumerate() {
        let function_id =
            u32::try_from(function_index).expect("bounded by the module function table");
        for (index, param) in function.params.iter().enumerate() {
            values.push((
                param.value,
                param.ty,
                ValueDef::Param {
                    function: function_id,
                    index: u32::try_from(index).expect("bounded by the function's parameters"),
                },
            ));
        }
        for block in &function.blocks {
            for (index, instruction) in block.instructions.iter().enumerate() {
                if let Some(result) = instruction.result {
                    let ty = all_definitions[function_index]
                        .get(&result)
                        .copied()
                        .unwrap_or(TypeId(0));
                    values.push((
                        result,
                        ty,
                        ValueDef::Instr {
                            function: function_id,
                            block: block.id,
                            index: u32::try_from(index)
                                .expect("bounded by the block's instructions"),
                        },
                    ));
                }
                if let Some(aux) = instruction.aux {
                    let ty = all_definitions[function_index]
                        .get(&aux)
                        .copied()
                        .unwrap_or(TypeId(0));
                    values.push((
                        aux,
                        ty,
                        ValueDef::Aux {
                            function: function_id,
                            block: block.id,
                            index: u32::try_from(index)
                                .expect("bounded by the block's instructions"),
                        },
                    ));
                }
            }
        }
    }

    let mut rebuilt = Module {
        names: module.names.clone(),
        types: type_table,
        structs: module.structs.clone(),
        functions,
        values,
    };
    prune_types(&mut rebuilt);
    rebuilt.sort_tables();
    RebuiltModule {
        module: rebuilt,
        function_reports,
        value_maps,
    }
}

/// The definitions of a cloned extern function: its parameters and,
/// when it carries a body (the parser accepts blocks for extern
/// functions and the verifier checks those bodies), its
/// instructions' results and trap flags with their original types,
/// so the assembled values table does not mis-type them.
fn extern_definitions(module: &Module, function: &Function) -> BTreeMap<ValueId, TypeId> {
    let mut definitions = BTreeMap::new();
    for param in &function.params {
        definitions.insert(param.value, param.ty);
    }
    for block in &function.blocks {
        for instruction in &block.instructions {
            for value in [instruction.result, instruction.aux] {
                if let Some(value) = value
                    && let Some(ty) = module.value_type(value)
                {
                    definitions.insert(value, ty);
                }
            }
        }
    }
    definitions
}

/// Prunes type-table entries no definition, parameter, return type,
/// struct field, or surviving type references (a folded checked
/// site leaves its bool aux type unused), renumbering the
/// survivors in their original order so the printed module
/// reparses to the same table.
fn prune_types(module: &mut Module) {
    let mut alive = vec![false; module.types.len()];
    let mut work: Vec<TypeId> = Vec::new();
    for function in &module.functions {
        for param in &function.params {
            work.push(param.ty);
        }
        work.push(function.return_type);
    }
    for value in &module.values {
        work.push(value.1);
    }
    for struct_decl in &module.structs {
        for ty in &struct_decl.field_types {
            work.push(*ty);
        }
    }
    while let Some(ty) = work.pop() {
        let index = ty.0 as usize;
        if index >= alive.len() || alive[index] {
            continue;
        }
        alive[index] = true;
        if let Some(element) = module.types[index].element {
            work.push(element);
        }
    }
    let mut mapping = vec![TypeId(0); module.types.len()];
    let mut types: Vec<TirType> = Vec::new();
    for (index, is_alive) in alive.iter().enumerate() {
        if *is_alive {
            mapping[index] =
                TypeId(u32::try_from(types.len()).expect("bounded by the module type table"));
            types.push(module.types[index]);
        }
    }
    if types.len() == module.types.len() {
        return;
    }
    let resolve = |ty: &mut TypeId, mapping: &[TypeId]| {
        if let Some(new) = mapping.get(ty.0 as usize) {
            *ty = *new;
        }
    };
    module.types = types;
    for function in &mut module.functions {
        for param in &mut function.params {
            resolve(&mut param.ty, &mapping);
        }
        resolve(&mut function.return_type, &mapping);
    }
    for value in &mut module.values {
        resolve(&mut value.1, &mapping);
    }
    for struct_decl in &mut module.structs {
        for ty in &mut struct_decl.field_types {
            resolve(ty, &mapping);
        }
    }
    for ty in &mut module.types {
        if let Some(element) = &mut ty.element {
            resolve(element, &mapping);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::unchecked_of;
    use wpso_core::semantics::eval;
    use wpso_tir::model::{Opcode, TypeKind};

    /// Block rule `checked.result_unchecked`: with the trap flag a
    /// decided non-trap constant, the checked result equals the
    /// unchecked counterpart's result. Exhaustive over 8-bit
    /// operands; trapping operand pairs (whose flags decide to
    /// trap) are outside the rule and skipped. Checked div and rem
    /// have no counterpart (the plain forms trap) and must fail
    /// closed.
    #[test]
    fn checked_result_matches_unchecked_when_non_trapping() {
        assert_eq!(unchecked_of(Opcode::CheckedDiv), None);
        assert_eq!(unchecked_of(Opcode::CheckedRem), None);
        for checked in [
            Opcode::CheckedAdd,
            Opcode::CheckedSub,
            Opcode::CheckedMul,
            Opcode::CheckedShl,
            Opcode::CheckedShr,
        ] {
            let unchecked = unchecked_of(checked)
                .unwrap_or_else(|| panic!("{checked:?} has no unchecked counterpart"));
            for a in 0u64..=255 {
                for b in 0u64..=255 {
                    let Some(outcome) = eval(checked, TypeKind::U8, a, b) else {
                        continue;
                    };
                    if outcome.flag != Some(false) {
                        continue;
                    }
                    let plain = eval(unchecked, TypeKind::U8, a, b)
                        .unwrap_or_else(|| panic!("{unchecked:?}({a}, {b}) did not evaluate"));
                    assert_eq!(
                        outcome.result & 0xff,
                        plain.result & 0xff,
                        "{checked:?}({a}, {b}) result mismatch"
                    );
                }
            }
        }
    }
}
