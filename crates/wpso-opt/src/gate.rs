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
//!   computed bits are compared, and so are the fixed fields
//!   (branch targets, callee, constant bits, flags) - a rebuild
//!   defect that corrupted a store offset or a branch target must
//!   not pass.
//! * Live-out pure values are compared at their consumers through
//!   each side's own simulation; the rebuild's old-to-new value
//!   map backs the optimized side's leaf fallback.
//! * A folded `cond_branch` (rebuilt to `branch`) must have a
//!   baseline condition that is the same constant in every round,
//!   matching the taken edge.
//!
//! Leaf values are drawn from a seeded generator, masked to the
//! value's type: bool leaves take 0 or 1, scalar leaves uniform
//! bits within their width, and composite-typed results carry 0.
//! The same leaf values feed the baseline value id and the
//! rebuilt value id it maps to.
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
use wpso_tir::model::{Block, Function, Instruction, Module, Opcode, TypeKind, ValueId};
use wpso_tir::verify::{Verifier, VerifyError};

use wpso_core::effect::{Class, classify};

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
            } => write!(
                f,
                "differential failure in fn {function} block {block}: {detail}"
            ),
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
///
/// # Panics
///
/// Panics when a function index does not fit the u32 id space; the
/// module's own function table bounds it.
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
        let function_index = u32::try_from(function_index).expect("bounded by the module table");
        check_function(
            baseline,
            optimized,
            function_index,
            &value_maps[function_index as usize],
            rounds,
            seed ^ (u64::from(function_index) << 32),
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
        Self { state: seed | 1 }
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
///
/// The map accumulates across the blocks of one function in block
/// order: a pure definition an earlier block computed stays visible
/// to later blocks, so a baseline whose cross-block pure values the
/// rebuild replaced with equivalent leaves still simulates to the
/// same numbers as the rebuild.
fn simulate_block(
    module: &Module,
    block: &Block,
    input: &dyn Fn(ValueId) -> u64,
    values: &mut BTreeMap<ValueId, u64>,
) {
    let operand = |value: ValueId, values: &BTreeMap<ValueId, u64>| -> u64 {
        values.get(&value).copied().unwrap_or_else(|| input(value))
    };
    for instruction in &block.instructions {
        let kind_of = |value: ValueId| -> TypeKind {
            module
                .value_type(value)
                .map_or(TypeKind::U32, |t| module.types[t.0 as usize].kind)
        };
        match classify(instruction.opcode) {
            Class::Pure => {
                let Some(result) = instruction.result else {
                    continue;
                };
                let kind = kind_of(result);
                match instruction.opcode {
                    Opcode::ConstInt | Opcode::ConstChar | Opcode::ConstFloat => {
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
                    Opcode::Select => {
                        if let (Some(cond), Some(t), Some(f)) =
                            (instruction.lhs, instruction.rhs, instruction.select_false)
                        {
                            let selected = if operand(cond, values) & 1 == 1 { t } else { f };
                            let picked = operand(selected, values);
                            values.insert(result, picked);
                        }
                    }
                    _ => {
                        let Some(lhs_value) = instruction.lhs else {
                            continue;
                        };
                        let a = operand(lhs_value, values);
                        // Unary opcodes (neg, bit_not, logical_not, and
                        // the casts; the evaluator declines the
                        // casts) evaluate over their single operand,
                        // so the value is observable instead of
                        // falling to the zero fallback on both
                        // sides. Anything else without its rhs is
                        // outside the protocol.
                        let b = match instruction.rhs {
                            Some(rhs_value) => operand(rhs_value, values),
                            None => match instruction.opcode {
                                Opcode::Neg
                                | Opcode::BitNot
                                | Opcode::LogicalNot
                                | Opcode::CastBitcast
                                | Opcode::CastTrunc
                                | Opcode::CastExtend
                                | Opcode::CastIntToPtr
                                | Opcode::CastPtrToInt => 0,
                                _ => continue,
                            },
                        };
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
        let assigned = draw_leaf_values(baseline, &leaves, &mut generator);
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
        check_round(
            baseline_function,
            optimized_function,
            function_index,
            &baseline_values,
            &optimized_values,
            &baseline_input,
            &optimized_input,
        )?;
    }
    Ok(())
}

/// Draws one round's leaf values from the generator, masked to each
/// leaf's type: bool leaves take 0 or 1, scalar leaves uniform bits
/// within their width, and unit-typed results carry no value.
fn draw_leaf_values(
    module: &Module,
    leaves: &[ValueId],
    generator: &mut XorShift,
) -> BTreeMap<ValueId, u64> {
    let mut assigned: BTreeMap<ValueId, u64> = BTreeMap::new();
    for leaf in leaves {
        let kind = module
            .value_type(*leaf)
            .map_or(TypeKind::U32, |t| module.types[t.0 as usize].kind);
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
    assigned
}

/// Differentially compares one round's simulated bodies: the blocks
/// pair one-to-one, every pinned instruction's operands agree, and a
/// folded `cond_branch` took the edge the baseline's constant
/// condition selects.
fn check_round(
    baseline_function: &Function,
    optimized_function: &Function,
    function_index: u32,
    baseline_values: &BTreeMap<ValueId, u64>,
    optimized_values: &BTreeMap<ValueId, u64>,
    baseline_input: &dyn Fn(ValueId) -> u64,
    optimized_input: &dyn Fn(ValueId) -> u64,
) -> Result<(), GateError> {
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
        let block_id = u32::try_from(block_id).expect("bounded by the function's block table");
        let baseline_pinned = pinned_instructions(baseline_block);
        let optimized_pinned = pinned_instructions(optimized_block);
        if baseline_pinned.len() != optimized_pinned.len() {
            return Err(GateError::Differential {
                function: function_index,
                block: block_id,
                detail: format!(
                    "pinned instruction count changed: {} vs {}",
                    baseline_pinned.len(),
                    optimized_pinned.len()
                ),
            });
        }
        for (pair, (left, right)) in baseline_pinned
            .iter()
            .zip(optimized_pinned.iter())
            .enumerate()
        {
            let folded_pair = (left.opcode, right.opcode) == (Opcode::CondBranch, Opcode::Branch);
            if left.opcode != right.opcode && !folded_pair {
                return Err(GateError::Differential {
                    function: function_index,
                    block: block_id,
                    detail: format!("pinned instruction {pair} opcode changed"),
                });
            }
            if folded_pair {
                check_folded_branch(
                    left,
                    right,
                    baseline_values,
                    baseline_input,
                    function_index,
                    block_id,
                    pair,
                )?;
                continue;
            }
            let left_operands = operands_of(left);
            let right_operands = operands_of(right);
            if left_operands.len() != right_operands.len() {
                return Err(GateError::Differential {
                    function: function_index,
                    block: block_id,
                    detail: format!("pinned instruction {pair} arity changed"),
                });
            }
            for (index, (a, b)) in left_operands.iter().zip(right_operands.iter()).enumerate() {
                let left_value = resolved_value(baseline_values, baseline_input, *a);
                let right_value = resolved_value(optimized_values, optimized_input, *b);
                if left_value != right_value {
                    return Err(GateError::Differential {
                        function: function_index,
                        block: block_id,
                        detail: format!(
                            "pinned instruction {pair} operand {index}: {left_value} vs {right_value}"
                        ),
                    });
                }
            }
            // The fixed fields compare structurally: a rebuild
            // defect that corrupted a branch target, a callee, a
            // store offset, or a flag must not pass the gate.
            if (
                left.target,
                left.false_target,
                left.callee_id,
                left.const_bits,
                left.flags,
            ) != (
                right.target,
                right.false_target,
                right.callee_id,
                right.const_bits,
                right.flags,
            ) {
                return Err(GateError::Differential {
                    function: function_index,
                    block: block_id,
                    detail: format!("pinned instruction {pair} fixed fields changed"),
                });
            }
        }
    }
    Ok(())
}

/// Checks one folded `cond_branch` → `branch` pair: the baseline's
/// simulated condition must select the edge the rebuilt `branch`
/// took.
fn check_folded_branch(
    left: &Instruction,
    right: &Instruction,
    baseline_values: &BTreeMap<ValueId, u64>,
    baseline_input: &dyn Fn(ValueId) -> u64,
    function_index: u32,
    block_id: u32,
    pair: usize,
) -> Result<(), GateError> {
    let Some(condition) = left.lhs else {
        return Ok(());
    };
    let observed = resolved_value(baseline_values, baseline_input, condition);
    let expected_target = if observed & 1 == 1 {
        left.target
    } else {
        left.false_target
    };
    if right.target != expected_target {
        return Err(GateError::Differential {
            function: function_index,
            block: block_id,
            detail: format!("folded branch took the wrong edge at pinned {pair}"),
        });
    }
    Ok(())
}

/// The value `value` computed in one body's simulation: the simulated
/// definition when present, the drawn input otherwise.
fn resolved_value(
    values: &BTreeMap<ValueId, u64>,
    input: &dyn Fn(ValueId) -> u64,
    value: ValueId,
) -> u64 {
    values.get(&value).copied().unwrap_or_else(|| input(value))
}

/// A block's non-pure instructions (pinned and opaque), in order.
fn pinned_instructions(block: &Block) -> Vec<&Instruction> {
    block
        .instructions
        .iter()
        .filter(|i| !matches!(classify(i.opcode), Class::Pure))
        .collect()
}

/// Simulates a whole function in block order over one shared value
/// map: pure definitions are computed and stay visible to every
/// later block, pinned results and parameters take the input's
/// value.
fn simulate_function(
    module: &Module,
    function_index: u32,
    input: &dyn Fn(ValueId) -> u64,
) -> BTreeMap<ValueId, u64> {
    let function = &module.functions[function_index as usize];
    let mut values: BTreeMap<ValueId, u64> = BTreeMap::new();
    for block in &function.blocks {
        simulate_block(module, block, input, &mut values);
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
            if !matches!(classify(instruction.opcode), Class::Pure)
                && let Some(result) = instruction.result
            {
                leaves.push(result);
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
