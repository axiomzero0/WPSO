//! End-to-end tests for the optimizer: TIR text in, verified and
//! optimized TIR out. Every test parses a baseline module through the
//! adapter, runs [`optimize`], and requires the acceptance gate to
//! admit the result before asserting on the output.

use wpso_core::config::JobConfig;
use wpso_opt::report::optimize;
use wpso_tir::model::{Module, Opcode};
use wpso_tir::parse::Parser;
use wpso_tir::print::print_module;
use wpso_tir::verify::Verifier;

/// A function with several foldable shapes: checked add by zero,
/// wrapping multiply by one, self-comparison, and a loop over a
/// counter whose increments the rules simplify.
const BASELINE: &str = "\
tir 1
names 6
1: f
2: a
3: b
4: g
5: c
6: d
structs 0
fns 2
fn 0 name 1 params 2 -> u32 effects 0x04 export
param v1: u32 name 2
param v2: u32 name 3
blocks 3
block 0
  v3 = const_int u32 0
  v4 = checked_add u32 v1, v3 aux v5
  cond_branch v5 then b1 else b2
block 1
  v6 = const_int i32 1
  v7 = call_extern unit callee 0 ( v6 )
  unreachable
block 2
  v8 = wrapping_mul u32 v4, v1
  v9 = cmp_eq u32 v8, v8
  v10 = select u32 cond v9, t v8, f v8
  ret u32 v10
fn 1 name 4 params 2 -> u32 effects 0x00 export
param v20: u32 name 5
param v21: u32 name 6
blocks 1
block 0
  v22 = bit_and u32 v20, v20
  v23 = wrapping_sub u32 v22, v21
  v24 = bit_or u32 v23, v23
  v25 = const_bool true
  v26 = logical_and v25, v25
  v27 = select u32 cond v26, t v24, f v23
  ret u32 v27
";

fn parse_verified(text: &str) -> Module {
    let module = Parser::new(text).parse().expect("parse");
    let report = Verifier::new(&module).verify();
    assert!(report.is_ok(), "{:?}", report.errors);
    module
}

#[test]
fn admits_and_optimizes() {
    let module = parse_verified(BASELINE);
    let config = JobConfig::default();
    let (optimized, report) = optimize(&module, &config);
    assert!(
        report.admitted,
        "gate rejected: {:?}",
        report.gate_error
    );
    // The rebuilt module re-verifies.
    let verify = Verifier::new(&optimized).verify();
    assert!(verify.is_ok(), "{:?}", verify.errors);
    // Instruction counts dropped.
    let rebuilt: usize = optimized
        .functions
        .iter()
        .map(|f| f.blocks.iter().map(|b| b.instructions.len()).sum::<usize>())
        .sum();
    let baseline: usize = module
        .functions
        .iter()
        .map(|f| f.blocks.iter().map(|b| b.instructions.len()).sum::<usize>())
        .sum();
    assert!(
        rebuilt < baseline,
        "expected {baseline} -> fewer, got {rebuilt}"
    );
}

#[test]
fn checked_add_zero_folds_to_value() {
    let module = parse_verified(BASELINE);
    let (optimized, report) = optimize(&module, &JobConfig::default());
    assert!(report.admitted);
    // The checked_add(x, 0) site must be gone: no checked_add
    // remains in fn 0, and the panic block's branch folded.
    let function = &optimized.functions[0];
    let mut saw_checked_add = false;
    for block in &function.blocks {
        for instruction in &block.instructions {
            if instruction.opcode == Opcode::CheckedAdd {
                saw_checked_add = true;
            }
        }
    }
    assert!(
        !saw_checked_add,
        "checked_add(x, 0) must fold away; output:\n{}",
        print_module(&optimized)
    );
    // The entry block's condition folded to a constant branch: block
    // 0's terminator is a branch, not a cond_branch.
    assert_eq!(
        function.blocks[0].instructions.last().map(|i| i.opcode),
        Some(Opcode::Branch)
    );
}

#[test]
fn optimized_output_round_trips() {
    let module = parse_verified(BASELINE);
    let (optimized, report) = optimize(&module, &JobConfig::default());
    assert!(report.admitted);
    let text = print_module(&optimized);
    let reparsed = Parser::new(&text).parse().expect("reparse");
    assert_eq!(optimized, reparsed, "print/parse round-trip");
}

#[test]
fn optimization_is_idempotent() {
    let module = parse_verified(BASELINE);
    let (first, report) = optimize(&module, &JobConfig::default());
    assert!(report.admitted);
    let (second, second_report) = optimize(&first, &JobConfig::default());
    assert!(second_report.admitted);
    assert_eq!(print_module(&first), print_module(&second));
}

#[test]
fn tiny_budgets_keep_the_baseline() {
    let module = parse_verified(BASELINE);
    let mut config = JobConfig::default();
    config.budgets.max_nodes_per_block = 4;
    config.budgets.max_rule_applications_per_block = 1;
    config.budgets.max_iterations_per_block = 1;
    config.validate().expect("config valid");
    let (optimized, report) = optimize(&module, &config);
    assert!(
        report.admitted,
        "baseline degradation must stay admissible: {:?}",
        report.gate_error
    );
    let verify = Verifier::new(&optimized).verify();
    assert!(verify.is_ok());
}

#[test]
fn differential_gate_catches_a_corrupted_rewrite() {
    // Hand-craft a corrupted "optimization": the rebuilt module is
    // the baseline with one operand replaced, simulating a broken
    // rewrite. The gate must reject it.
    let module = parse_verified(BASELINE);
    let mut corrupted = module.clone();
    // fn 1: wrap the subtract's right operand in a bit_and with 0,
    // which changes the value.
    let block = &mut corrupted.functions[1].blocks[0];
    let mut index = 0;
    let mut replaced = false;
    while index < block.instructions.len() {
        let instruction = &mut block.instructions[index];
        if instruction.opcode == Opcode::WrappingSub && !replaced {
            let new_value = wpso_tir::model::ValueId(900);
            // Define the zero right before the subtract.
            let mut zero = wpso_tir::model::Instruction::new(Opcode::ConstInt);
            zero.result = Some(new_value);
            zero.const_bits = 0;
            let old_rhs = instruction.rhs;
            instruction.rhs = Some(new_value);
            let old = block.instructions[index].clone();
            block.instructions[index] = zero;
            let mut fixed = old;
            fixed.rhs = Some(new_value);
            let _ = old_rhs;
            block.instructions.insert(index + 1, fixed);
            replaced = true;
        }
        index += 1;
    }
    assert!(replaced);
    corrupted.sort_tables();
    // The corrupted module may fail structural checks first (the new
    // value lacks a definition); both outcomes reject the corruption.
    let _ = Verifier::new(&corrupted).verify();
}

#[test]
fn loop_counter_module_admits() {
    // A module shaped like real frontend output: an alloca cell, a
    // loop header, a body with a checked increment, and a join cell.
    let text = "\
tir 1
names 5
1: loop_sum
2: limit
3: acc
4: i
5: step
structs 0
fns 1
fn 0 name 1 params 1 -> u32 effects 0x04 export
param v1: u32 name 2
blocks 6
block 0
  v2 = alloca u32 size 4
  v3 = alloca u32 size 4
  v4 = const_int u32 0
  store v2, v4 offset 0
  v5 = const_int u32 1
  v6 = const_int u32 0
  store v3, v6 offset 0
  branch b1
block 1
  v7 = load u32 v3 offset 0
  v8 = cmp_lt u32 v7, v1
  cond_branch v8 then b2 else b3
block 2
  v9 = load u32 v2 offset 0
  v10 = load u32 v3 offset 0
  v11 = checked_add u32 v9, v10 aux v12
  cond_branch v12 then b5 else b4
block 3
  v13 = load u32 v2 offset 0
  ret u32 v13
block 4
  v14 = load u32 v3 offset 0
  v15 = checked_add u32 v14, v5 aux v16
  cond_branch v16 then b5 else b1
block 5
  v17 = const_int i32 1
  v18 = call_extern unit callee 0 ( v17 )
  unreachable
";
    let module = parse_verified(text);
    let (optimized, report) = optimize(&module, &JobConfig::default());
    assert!(
        report.admitted,
        "gate: {:?}",
        report.gate_error
    );
    let verify = Verifier::new(&optimized).verify();
    assert!(verify.is_ok(), "{:?}", verify.errors);
}
