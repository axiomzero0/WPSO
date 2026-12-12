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
//! the wrapped result and the trap flag; when both projections
//! extract to the same checked node, they share the one instruction.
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
use crate::saturation::{build_block_graph, saturate, SaturationStats};

/// Statistics of one rebuilt function.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct FunctionReport {
    /// Per-block saturation statistics, in block order.
    pub block_stats: Vec<SaturationStats>,
    /// Branch folds applied (`control.cond_branch_constant`).
    pub branch_folds: usize,
}

/// The block-level verified rules applied by the rebuild; the
/// acceptance gate admits these names in addition to the catalog.
pub const BLOCK_LEVEL_RULES: [&str; 1] = ["control.cond_branch_constant"];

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
#[must_use]
pub fn rebuild_function(
    module: &Module,
    function_index: u32,
    config: &JobConfig,
    rules: &[wpso_rules::pattern::Rule],
    id_start: u32,
) -> RebuiltFunction {
    let function = &module.functions[function_index as usize];
    let mut next_id = id_start.max(
        module.values.last().map_or(1, |(v, _, _)| v.0 + 1).max(1),
    );
    let mut value_map: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    for param in &function.params {
        value_map.insert(param.value, param.value);
    }
    let mut new_types: Vec<TirType> = Vec::new();
    let mut type_reverse: BTreeMap<TirType, TypeId> = module
        .types
        .iter()
        .enumerate()
        .map(|(index, ty)| (*ty, TypeId(index as u32)))
        .collect();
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
        let block_graph = match built {
            Ok(graph) => graph,
            Err(_) => {
                // Budget degradation: emit the block unchanged with
                // identity mappings and no statistics.
                for instruction in &block.instructions {
                    if let Some(result) = instruction.result {
                        value_map.insert(result, result);
                        if let Some(ty) = module.value_type(result) {
                            definitions.insert(result, ty);
                        }
                    }
                }
                new_blocks.push(Block {
                    id: block.id,
                    instructions: block.instructions.clone(),
                });
                report.block_stats.push(SaturationStats::default());
                continue;
            }
        };
        let mut block_graph = block_graph;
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
                pure_defs: &pure_defs,
                live_out: &live_out[block.id.0 as usize],
                value_map: &mut value_map,
                instructions: &mut instructions,
                extractor: Extractor::new(&block_graph.graph, config.weights.clone()),
                materialized: BTreeMap::new(),
                node_results: BTreeMap::new(),
                next_id: &mut next_id,
                base_types: module.types.len() as u32,
                new_types: &mut new_types,
                type_reverse: &mut type_reverse,
                definitions: &mut definitions,
                branch_folds: 0,
            };
            rebuilder.run(block);
            report.branch_folds += rebuilder.branch_folds;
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

/// The per-block rebuild state machine.
struct BlockRebuilder<'a> {
    module: &'a Module,
    graph: &'a EGraph,
    value_class: &'a BTreeMap<ValueId, ClassId>,
    pure_defs: &'a BTreeSet<ValueId>,
    live_out: &'a BTreeSet<ValueId>,
    value_map: &'a mut BTreeMap<ValueId, ValueId>,
    instructions: &'a mut Vec<Instruction>,
    extractor: Extractor<'a>,
    materialized: BTreeMap<ClassId, ValueId>,
    node_results: BTreeMap<NodeId, (ValueId, Option<ValueId>)>,
    next_id: &'a mut u32,
    base_types: u32,
    new_types: &'a mut Vec<TirType>,
    type_reverse: &'a mut BTreeMap<TirType, TypeId>,
    definitions: &'a mut BTreeMap<ValueId, TypeId>,
    branch_folds: usize,
}

impl<'a> BlockRebuilder<'a> {
    /// Rebuilds one block: emits pinned instructions in order,
    /// materializes live-out pure values, then the terminator.
    fn run(&mut self, block: &Block) {
        let has_terminator = !block.instructions.is_empty();
        let body_len = block.instructions.len().saturating_sub(1);
        for instruction in &block.instructions[..body_len] {
            match classify(instruction.opcode) {
                Class::Pure => {}
                Class::Opaque | Class::Pinned => self.emit_pinned(instruction),
            }
        }
        // Live-out pure values, ascending original id.
        for value in self.live_out.iter().copied().collect::<Vec<_>>() {
            if self.pure_defs.contains(&value) {
                self.remap(Some(value));
            }
        }
        if has_terminator {
            self.emit_terminator(&block.instructions[body_len]);
        }
    }

    /// Emits one pinned or opaque instruction with remapped operands
    /// and a fresh result id.
    fn emit_pinned(&mut self, instruction: &Instruction) {
        let mut rebuilt = instruction.clone();
        if let Some(result) = instruction.result {
            let new_id = ValueId(*self.next_id);
            *self.next_id += 1;
            rebuilt.result = Some(new_id);
            let ty = module_type_of(self.module, result);
            self.definitions.insert(new_id, ty);
            self.value_map.insert(result, new_id);
        }
        self.remap_operands(&mut rebuilt);
        self.instructions.push(rebuilt);
    }

    /// Emits the terminator, folding a constant-condition
    /// `cond_branch` to the taken edge.
    fn emit_terminator(&mut self, terminator: &Instruction) {
        if terminator.opcode == Opcode::CondBranch {
            if let Some(condition) = terminator.lhs {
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
        }
        let mut rebuilt = terminator.clone();
        self.remap_operands(&mut rebuilt);
        self.instructions.push(rebuilt);
    }

    /// Remaps one operand: materializes pure block-local definitions
    /// on demand, maps everything else through the function map.
    fn remap(&mut self, value: Option<ValueId>) -> Option<ValueId> {
        let value = value?;
        if self.pure_defs.contains(&value) {
            if let Some(class) = self.value_class.get(&value).copied() {
                if let Some(new) = self.materialize_class(class) {
                    self.value_map.insert(value, new);
                    return Some(new);
                }
            }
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
    fn materialize_class(&mut self, class: ClassId) -> Option<ValueId> {
        let class = self.graph.canonical(class);
        if let Some(existing) = self.materialized.get(&class) {
            return Some(*existing);
        }
        let node_index = self.extractor.best_node(class)?;
        let node = self.graph.node(node_index.0 as usize);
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
                let instruction = const_instruction(kind, bits);
                Some(self.emit(instruction, ty))
            }
            Symbol::ConstBool(value) => {
                let ty = self.intern_kind(TypeKind::Bool);
                let mut instruction = Instruction::new(Opcode::ConstBool);
                instruction.const_bits = u64::from(value);
                Some(self.emit(instruction, ty))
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
                let result = ValueId(*self.next_id);
                *self.next_id += 1;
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
                    let aux = ValueId(*self.next_id);
                    *self.next_id += 1;
                    instruction.aux = Some(aux);
                    flag_value = Some(aux);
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
                if flag {
                    flag_value
                } else {
                    Some(result)
                }
            }
        }
    }

    /// Emits one instruction, assigning its result value id and
    /// recording the definition's type.
    fn emit(&mut self, mut instruction: Instruction, ty: TypeId) -> ValueId {
        let result = ValueId(*self.next_id);
        *self.next_id += 1;
        instruction.result = Some(result);
        self.instructions.push(instruction);
        self.definitions.insert(result, ty);
        result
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
        let id = TypeId(self.base_types + self.new_types.len() as u32);
        self.new_types.push(ty);
        self.type_reverse.insert(ty, id);
        id
    }
}

use wpso_core::effect::{classify, Class};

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
                    if let Some(def_block) = def_block {
                        if def_block != block.id.0 {
                            sets[def_block as usize].insert(used);
                        }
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
#[must_use]
pub fn rebuild_module(module: &Module, config: &JobConfig) -> RebuiltModule {
    let rules = wpso_rules::catalog::catalog();
    let mut functions: Vec<Function> = Vec::with_capacity(module.functions.len());
    let mut function_reports = Vec::new();
    let mut value_maps = Vec::new();
    let mut type_table: Vec<TirType> = module.types.clone();
    let mut all_definitions: Vec<BTreeMap<ValueId, TypeId>> =
        vec![BTreeMap::new(); module.functions.len()];

    let mut next_id: u32 = module.values.last().map_or(1, |(v, _, _)| v.0 + 1).max(1);
    for (function_index, function) in module.functions.iter().enumerate() {
        if function.is_extern {
            functions.push(function.clone());
            function_reports.push(FunctionReport::default());
            value_maps.push(BTreeMap::new());
            let mut definitions = BTreeMap::new();
            for param in &function.params {
                definitions.insert(param.value, param.ty);
            }
            all_definitions[function_index] = definitions;
            continue;
        }
        let rebuilt = rebuild_function(module, function_index as u32, config, &rules, next_id);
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
        for (index, param) in function.params.iter().enumerate() {
            values.push((
                param.value,
                param.ty,
                ValueDef::Param {
                    function: function_index as u32,
                    index: index as u32,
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
                            function: function_index as u32,
                            block: block.id,
                            index: index as u32,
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
                            function: function_index as u32,
                            block: block.id,
                            index: index as u32,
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
    rebuilt.sort_tables();
    RebuiltModule {
        module: rebuilt,
        function_reports,
        value_maps,
    }
}
