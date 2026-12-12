//! End-to-end tests for the optimizer: TIR text in, verified and
//! optimized TIR out. Every test parses a baseline module through the
//! adapter, runs [`optimize`], and requires the acceptance gate to
//! admit the result before asserting on the output.

use std::collections::BTreeMap;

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
    assert!(report.admitted, "gate rejected: {:?}", report.gate_error);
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
    // rewrite. The corrupted module stays structurally valid, so the
    // gate's differential check must be the one that rejects it.
    let module = parse_verified(BASELINE);
    let mut corrupted = module.clone();
    // fn 1: subtract the operand from itself instead of the second
    // parameter, which changes the value but keeps every value
    // defined and every shape check passing.
    let block = &mut corrupted.functions[1].blocks[0];
    let mut corrupted_operand = false;
    for instruction in &mut block.instructions {
        if instruction.opcode == Opcode::WrappingSub {
            instruction.rhs = instruction.lhs;
            corrupted_operand = true;
        }
    }
    assert!(corrupted_operand, "test setup must find the subtract");
    assert!(
        Verifier::new(&corrupted).verify().is_ok(),
        "the corrupted module must stay structurally valid"
    );
    let value_maps: Vec<BTreeMap<wpso_tir::model::ValueId, wpso_tir::model::ValueId>> = module
        .functions
        .iter()
        .map(|function| {
            let mut map = BTreeMap::new();
            for param in &function.params {
                map.insert(param.value, param.value);
            }
            map
        })
        .collect();
    let result = wpso_opt::gate::admit(&module, &corrupted, &value_maps, 16, 0x5eed);
    assert!(
        result.is_err(),
        "the gate must reject a value-changing rewrite"
    );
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
    assert!(report.admitted, "gate: {:?}", report.gate_error);
    let verify = Verifier::new(&optimized).verify();
    assert!(verify.is_ok(), "{:?}", verify.errors);
}

#[test]
fn float_constants_survive_the_rebuild() {
    // A used float constant must materialize as a const_float
    // instruction; dropping its definition would leave the rebuilt
    // module referencing an undefined value.
    let text = "\
tir 1
names 3
1: f
2: a
3: one
structs 0
fns 1
fn 0 name 1 params 1 -> f32 effects 0x00 export
param v1: f32 name 2
blocks 1
block 0
  v2 = const_float f32 0x000000003f800000
  v3 = add f32 v1, v2
  ret f32 v3
";
    let module = parse_verified(text);
    let (optimized, report) = optimize(&module, &JobConfig::default());
    assert!(report.admitted, "gate: {:?}", report.gate_error);
    let verify = Verifier::new(&optimized).verify();
    assert!(verify.is_ok(), "{:?}", verify.errors);
    let printed = print_module(&optimized);
    assert!(
        printed.contains("const_float"),
        "the float constant must survive: {printed}"
    );
}

#[test]
fn extern_function_bodies_keep_their_types() {
    // Extern functions may carry bodies (the parser accepts their
    // blocks and the verifier checks them); the rebuilt module must
    // keep those instructions' value types instead of defaulting
    // them.
    let text = "\
tir 1
names 3
1: ext
2: main
3: cell
structs 0
fns 2
fn 0 name 1 params 0 -> unit effects 0x00 extern
blocks 1
block 0
  v1 = alloca u32 size 4
  unreachable
fn 1 name 2 params 1 -> u32 effects 0x04 export
param v2: u32 name 3
blocks 3
block 0
  v3 = const_int u32 0
  v4 = checked_add u32 v2, v3 aux v5
  cond_branch v5 then b1 else b2
block 1
  v6 = const_int i32 1
  v7 = call_extern unit callee 0 ( v6 )
  unreachable
block 2
  ret u32 v4
";
    let module = parse_verified(text);
    let baseline_kind = |module: &Module, value: u32| {
        let ty = module
            .values
            .iter()
            .find(|(v, _, _)| v.0 == value)
            .map(|(_, ty, _)| *ty)
            .expect("value present");
        module.types[ty.0 as usize].kind
    };
    let (optimized, report) = optimize(&module, &JobConfig::default());
    assert!(report.admitted, "gate: {:?}", report.gate_error);
    assert_eq!(
        baseline_kind(&optimized, 1),
        wpso_tir::model::TypeKind::U32,
        "the extern body's alloca keeps its u32 type"
    );
}

#[test]
fn composite_typed_comparisons_do_not_panic() {
    // A comparison over composite-typed values is shape-checked only
    // for operand agreement, so it reaches the evaluator; the job
    // must fail closed (reject or admit) rather than panic.
    let text = "\
tir 1
names 4
1: f
2: cell
3: point
4: data
structs 1
struct 0 name 3 size 8 align 4 repr natural fields 1
  u32
fns 1
fn 0 name 1 params 1 -> bool effects 0x00 export
param v1: usize name 4
blocks 1
block 0
  v2 = load struct 0 v1 offset 0
  v3 = load struct 0 v1 offset 0
  v4 = cmp_eq struct 0 v2, v3
  ret bool v4
";
    let module = parse_verified(text);
    let (optimized, report) = optimize(&module, &JobConfig::default());
    if report.admitted {
        let verify = Verifier::new(&optimized).verify();
        assert!(verify.is_ok(), "{:?}", verify.errors);
    }
}

#[test]
fn constant_folds_extract_as_constants() {
    // The extraction must select the least-cost member: a folded
    // constant beats the operation that computes it, and the search
    // reports a saturated block.
    let text = "\
tir 1
names 2
1: f
2: a
structs 0
fns 1
fn 0 name 1 params 1 -> u32 effects 0x00 export
param v1: u32 name 2
blocks 1
block 0
  v2 = const_int u32 1
  v3 = const_int u32 2
  v4 = wrapping_add u32 v2, v3
  ret u32 v4
";
    let module = parse_verified(text);
    let (optimized, report) = optimize(&module, &JobConfig::default());
    assert!(report.admitted, "gate: {:?}", report.gate_error);
    let function = &optimized.functions[0];
    let mut saw_add = false;
    let mut folded_three = false;
    for block in &function.blocks {
        for instruction in &block.instructions {
            if instruction.opcode == Opcode::WrappingAdd {
                saw_add = true;
            }
            if instruction.opcode == Opcode::ConstInt && instruction.const_bits == 3 {
                folded_three = true;
            }
        }
    }
    assert!(
        !saw_add,
        "the folded add must not survive: {}",
        print_module(&optimized)
    );
    assert!(folded_three, "the folded constant must be emitted");
    let stats = &report.functions[0].block_stats[0];
    assert!(
        stats.outcome.is_saturated(),
        "the quiescent block must report saturation, not a budget"
    );
}
