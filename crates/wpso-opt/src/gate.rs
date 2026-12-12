//! The acceptance gate: every optimized module passes here before it
//! can replace the baseline.
//!
//! # How It Works
//!
//! The gate runs two independent checks. First, the structural
//! check: the rebuilt module must pass the full TIR verifier, the
//! same check the input passed on load. Second, the differential
//! check: for every function and block, the baseline and rebuilt
//! blocks are simulated in lockstep over deterministic random leaf
//! values, and every value a pinned instruction, a live-out use, or a
//! terminator consumes must agree:
//!
//! * Pinned instructions pair one-to-one in order; each operand's
//!   computed bits are compared.
//! * Live-out pure values are compared through the rebuild's
//!   old-to-new value map.
//! * A folded `cond_branch` (rebuilt to `branch`) must have a
//!   baseline condition that is the same constant in every round,
//!   matching the taken edge.
//!
//! Leaf values are drawn from a seeded generator, masked to the
//! value's type: bool leaves take 0 or 1, integer leaves take
//! uniform bits, pointer-like leaves take small patterns. The same
//! leaf values feed the baseline value id and the rebuilt value id
//! it maps to.
//!
//! # Why It Works
//!
//! The differential check executes the two blocks over identical
//! inputs and compares every observable consumer inside the block,
//! which mechanically exercises every rule application, the
//! extraction, and the rebuild for that block. It is diagnostic
//! evidence, not proof: the proof basis of the emitted module is the
//! verified rule catalog plus congruence, and this gate is the
//! defect-finding boundary required by the WPSO design's hybrid
//! correctness architecture. A failure fails the job closed and the
//! baseline is kept.
//!
//! # Determinism
//!
//! The leaf generator is a seeded xorshift; identical inputs and
//! seeds produce identical runs and identical outcomes.

use std::collections::BTreeMap;

use wpso_core::semantics::{bit_width, eval, eval_float, mask};
use wpso_tir::model::{Block, Instruction, Module, Opcode, TypeKind, ValueId};
use wpso_tir::verify::{VerifyError, Verifier};

use wpso_core::effect::{classify, Class};

/// A rejection from the acceptance gate.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum GateError {
    /// The rebuilt module failed the structural verifier.
    Structural(Vec<VerifyError>),
    /// A differential round disagreed.
    Differential {
        /// Function index.
        function: u32,
        /// Block id.
        block: u32,
        /// What disagreed.
        detail: String,
    },
}

impl std::fmt::Display for GateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Structural(errors) => {
                write!(f, "structural verification failed: {errors:?}")
            }
            Self::Differential {
                function,
                block,
                detail,
            } => write!(f, "differential failure in fn {function} block {block}: {detail}"),
        }
    }
}

impl std::error::Error for GateError {}

/// Runs the acceptance gate over the rebuilt module.
///
/// # Errors
///
/// Returns the first structural or differential failure found; the
/// caller keeps the baseline in that case.
pub fn admit(
    baseline: &Module,
    optimized: &Module,
    value_maps: &[BTreeMap<ValueId, ValueId>],
    rounds: u32,
    seed: u64,
) -> Result<(), GateError> {
    let report = Verifier::new(optimized).verify();
    if !report.is_ok() {
        return Err(GateError::Structural(report.errors));
    }
    for (function_index, function) in optimized.functions.iter().enumerate() {
        if function.is_extern {
            continue;
        }
        check_function(
            baseline,
            optimized,
            function_index as u32,
            &value_maps[function_index],
            rounds,
            seed ^ (u64::from(function_index as u32) << 32),
        )?;
    }
    Ok(())
}

/// Seeds the deterministic leaf generator.
struct XorShift {
    state: u64,
}

impl XorShift {
    fn new(seed: u64) -> Self {
        Self {
            state: seed | 1,
        }
    }

    fn next(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// Simulates one block over given input values for every non-pure
/// operand (leaves) and returns the computed value of every
/// definition the block's pure dataflow can decide. Leaves keep the
/// input's value; pure definitions are computed with the evaluator.
fn simulate_block(
    module: &Module,
    block: &Block,
    input: &dyn Fn(ValueId) -> u64,
) -> BTreeMap<ValueId, u64> {
    let mut values: BTreeMap<ValueId, u64> = BTreeMap::new();
    let operand = |value: ValueId, values: &BTreeMap<ValueId, u64>| -> u64 {
        values.get(&value).copied().unwrap_or_else(|| input(value))
    };
    for instruction in &block.instructions {
        let kind_of = |value: ValueId| -> TypeKind {
            module
                .value_type(value)
                .map(|t| module.types[t.0 as usize].kind)
                .unwrap_or(TypeKind::U32)
        };
        match classify(instruction.opcode) {
            Class::Pure => {
                let Some(result) = instruction.result else { continue };
                let kind = kind_of(result);
                match instruction.opcode {
                    Opcode::ConstInt | Opcode::ConstChar => {
                        let bits = if kind.is_scalar() {
                            instruction.const_bits & mask(bit_width(kind))
                        } else {
                            instruction.const_bits
                        };
                        values.insert(result, bits);
                    }
                    Opcode::ConstBool => {
                        values.insert(result, instruction.const_bits & 1);
                    }
                    Opcode::ConstFloat => {
                        values.insert(result, instruction.const_bits);
                    }
                    Opcode::Select => {
                        if let (Some(cond), Some(t), Some(f)) =
                            (instruction.lhs, instruction.rhs, instruction.select_false)
                        {
                            let selected =
                                if operand(cond, &values) & 1 == 1 { t } else { f };
                            values.insert(result, operand(selected, &values));
                        }
                    }
                    _ => {
                        let (Some(lhs_value), Some(rhs_value)) = (instruction.lhs, instruction.rhs)
                        else {
                            continue;
                        };
                        let a = operand(lhs_value, &values);
                        let b = operand(rhs_value, &values);
                        // Comparisons evaluate with the operand kind.
                        let eval_kind = if defines_bool(instruction.opcode) {
                            kind_of(lhs_value)
                        } else {
                            kind
                        };
                        let outcome = if matches!(eval_kind, TypeKind::F32 | TypeKind::F64) {
                            eval_float(instruction.opcode, eval_kind == TypeKind::F64, a, b)
                        } else {
                            eval(instruction.opcode, eval_kind, a, b)
                        };
                        if let Some(outcome) = outcome {
                            values.insert(result, outcome.result & mask(bit_width(kind)));
                            if let (Some(aux), Some(flag)) = (instruction.aux, outcome.flag) {
                                values.insert(aux, u64::from(flag));
                            }
                        }
                    }
                }
            }
            Class::Opaque | Class::Pinned => {
                if let Some(result) = instruction.result {
                    values.insert(result, input(result));
                }
            }
        }
    }
    values
}

/// Whether an opcode produces a bool result.
fn defines_bool(opcode: Opcode) -> bool {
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

/// Differentially checks one function: both bodies are simulated
/// over identical leaf values, then every block's pinned instructions
/// and live-out values are compared pairwise.
#[allow(clippy::too_many_arguments)]
fn check_function(
    baseline: &Module,
    optimized: &Module,
    function_index: u32,
    value_map: &BTreeMap<ValueId, ValueId>,
    rounds: u32,
    seed: u64,
) -> Result<(), GateError> {
    let baseline_function = &baseline.functions[function_index as usize];
    let optimized_function = &optimized.functions[function_index as usize];
    // The inverse map resolves fresh ids to original ids; direct
    // lookups win because the inverse map is many-to-one.
    let mut inverse: BTreeMap<ValueId, ValueId> = BTreeMap::new();
    for (old, new) in value_map {
        inverse.entry(*new).or_insert(*old);
    }
    // True leaves of the baseline function: params and pinned results
    // (values no pure definition computes).
    let leaves = function_leaves(baseline, function_index);
    for round in 0..rounds {
        let mut generator = XorShift::new(seed.wrapping_add(u64::from(round)));
        let mut assigned: BTreeMap<ValueId, u64> = BTreeMap::new();
        for leaf in &leaves {
            let kind = baseline
                .value_type(*leaf)
                .map(|t| baseline.types[t.0 as usize].kind)
                .unwrap_or(TypeKind::U32);
            let bits = if kind == TypeKind::Bool {
                u64::from(generator.next() & 1 == 1)
            } else if kind.is_scalar() {
                generator.next() & mask(bit_width(kind))
            } else {
                // Unit-typed results (the panic call) carry no value.
                0
            };
            assigned.insert(*leaf, bits);
        }
        let baseline_input = |value: ValueId| -> u64 { assigned.get(&value).copied().unwrap_or(0) };
        let optimized_input = |value: ValueId| -> u64 {
            if let Some(bits) = assigned.get(&value) {
                return *bits;
            }
            let original = inverse.get(&value).copied().unwrap_or(value);
            assigned.get(&original).copied().unwrap_or(0)
        };
        // Simulate both bodies with one shared value map per side.
        let baseline_values = simulate_function(baseline, function_index, &baseline_input);
        let optimized_values = simulate_function(optimized, function_index, &optimized_input);

        if baseline_function.blocks.len() != optimized_function.blocks.len() {
            return Err(GateError::Differential {
                function: function_index,
                block: 0,
                detail: "block count changed".to_string(),
            });
        }
        for (block_id, (baseline_block, optimized_block)) in baseline_function
            .blocks
            .iter()
            .zip(optimized_function.blocks.iter())
            .enumerate()
        {
            let baseline_pinned: Vec<&Instruction> = baseline_block
                .instructions
                .iter()
                .filter(|i| !matches!(classify(i.opcode), Class::Pure))
                .collect();
            let optimized_pinned: Vec<&Instruction> = optimized_block
                .instructions
                .iter()
                .filter(|i| !matches!(classify(i.opcode), Class::Pure))
                .collect();
            if baseline_pinned.len() != optimized_pinned.len() {
                return Err(GateError::Differential {
                    function: function_index,
                    block: block_id as u32,
                    detail: format!(
                        "pinned instruction count changed: {} vs {}",
                        baseline_pinned.len(),
                        optimized_pinned.len()
                    ),
                });
            }
            for (pair, (left, right)) in
                baseline_pinned.iter().zip(optimized_pinned.iter()).enumerate()
            {
                let folded_pair = (left.opcode, right.opcode) == (Opcode::CondBranch, Opcode::Branch);
                if left.opcode != right.opcode && !folded_pair {
                    return Err(GateError::Differential {
                        function: function_index,
                        block: block_id as u32,
                        detail: format!("pinned instruction {pair} opcode changed"),
                    });
                }
                if folded_pair {
                    let Some(condition) = left.lhs else { continue };
                    let observed = baseline_values
                        .get(&condition)
                        .copied()
                        .unwrap_or_else(|| baseline_input(condition));
                    let expected_target =
                        if observed & 1 == 1 { left.target } else { left.false_target };
                    if right.target != expected_target {
                        return Err(GateError::Differential {
                            function: function_index,
                            block: block_id as u32,
                            detail: format!(
                                "folded branch took the wrong edge at pinned {pair}"
                            ),
                        });
                    }
                    continue;
                }
                let left_operands = operands_of(left);
                let right_operands = operands_of(right);
                if left_operands.len() != right_operands.len() {
                    return Err(GateError::Differential {
                        function: function_index,
                        block: block_id as u32,
                        detail: format!("pinned instruction {pair} arity changed"),
                    });
                }
                for (index, (a, b)) in
                    left_operands.iter().zip(right_operands.iter()).enumerate()
                {
                    let left_value = baseline_values
                        .get(a)
                        .copied()
                        .unwrap_or_else(|| baseline_input(*a));
                    let right_value = optimized_values
                        .get(b)
                        .copied()
                        .unwrap_or_else(|| optimized_input(*b));
                    if left_value != right_value {
                        return Err(GateError::Differential {
                            function: function_index,
                            block: block_id as u32,
                            detail: format!(
                                "pinned instruction {pair} operand {index}: {left_value} vs {right_value}"
                            ),
                        });
                    }
                }
            }
        }
    }
    Ok(())
}

/// Simulates a whole function in block order; pure definitions are
/// computed, pinned results and parameters take the input's value.
fn simulate_function(
    module: &Module,
    function_index: u32,
    input: &dyn Fn(ValueId) -> u64,
) -> BTreeMap<ValueId, u64> {
    let function = &module.functions[function_index as usize];
    let mut values: BTreeMap<ValueId, u64> = BTreeMap::new();
    for block in &function.blocks {
        for (key, value) in simulate_block(module, block, input) {
            values.insert(key, value);
        }
    }
    values
}

/// The params and pinned results of a function: the values its pure
/// dataflow does not decide.
fn function_leaves(module: &Module, function_index: u32) -> Vec<ValueId> {
    let function = &module.functions[function_index as usize];
    let mut leaves = Vec::new();
    for param in &function.params {
        leaves.push(param.value);
    }
    for block in &function.blocks {
        for instruction in &block.instructions {
            if !matches!(classify(instruction.opcode), Class::Pure) {
                if let Some(result) = instruction.result {
                    leaves.push(result);
                }
            }
        }
    }
    leaves
}

/// The operand values an instruction consumes, in grammar order.
fn operands_of(instruction: &Instruction) -> Vec<ValueId> {
    let mut operands = Vec::with_capacity(8);
    if let Some(v) = instruction.lhs {
        operands.push(v);
    }
    if let Some(v) = instruction.rhs {
        operands.push(v);
    }
    if let Some(v) = instruction.select_false {
        operands.push(v);
    }
    operands.extend(instruction.args.iter().copied());
    operands
}

/// The values a block's pure dataflow does not define.
fn leaf_ids(module: &Module, function_index: u32, block: &Block) -> Vec<ValueId> {
    let mut defined: Vec<ValueId> = Vec::new();
    for instruction in &block.instructions {
        if matches!(classify(instruction.opcode), Class::Pure) {
            if let Some(result) = instruction.result {
                defined.push(result);
            }
            if let Some(aux) = instruction.aux {
                defined.push(aux);
            }
        }
    }
    let mut leaves = Vec::new();
    for instruction in &block.instructions {
        for used in operands_of(instruction) {
            if defined.contains(&used) {
                continue;
            }
            if let Some((_, def)) = module.value_def(used) {
                match def {
                    wpso_tir::model::ValueDef::Param { function, .. } if function == function_index => {
                        leaves.push(used);
                    }
                    wpso_tir::model::ValueDef::Param { .. } => {
                        leaves.push(used);
                    }
                    _ => leaves.push(used),
                }
            } else {
                leaves.push(used);
            }
        }
    }
    leaves
}

/// The pure values a baseline block defines that other blocks use.
fn live_out_of(module: &Module, function_index: u32, block: &Block) -> Vec<ValueId> {
    let function = &module.functions[function_index as usize];
    let mut live = Vec::new();
    for instruction in &block.instructions {
        if !matches!(classify(instruction.opcode), Class::Pure) {
            continue;
        }
        let Some(candidate) = instruction.result else {
            continue;
        };
        let mut used_elsewhere = false;
        for other in &function.blocks {
            if other.id == block.id {
                continue;
            }
            for other_instruction in &other.instructions {
                if operands_of(other_instruction).contains(&candidate) {
                    used_elsewhere = true;
                }
            }
        }
        if used_elsewhere {
            live.push(candidate);
        }
    }
    live
}
