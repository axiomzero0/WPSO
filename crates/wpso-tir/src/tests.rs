//! Unit tests for the TIR adapter: parser, printer, round-trip, and the
//! verifier's checks. Every check has one positive and one negative
//! case. The sample module mirrors real frontend output: a checked-add
//! function with its panic block, produced by the Tether frontend for
//! `fn add(a: u32, b: u32) -> u32 effects { panic } { return a + b; }`.

use crate::model::{BlockId, ValueDef, ValueId};
use crate::parse::Parser;
use crate::print::print_module;
use crate::verify::Verifier;

const SAMPLE: &str = "\
tir 1
names 3
1: add
2: a
3: b
structs 0
fns 1
fn 0 name 1 params 2 -> u32 effects 0x04 export
param v1: u32 name 2
param v2: u32 name 3
blocks 3
block 0
  v3 = checked_add u32 v1, v2 aux v4
  cond_branch v4 then b1 else b2
block 1
  v5 = const_int i32 1
  v6 = call_extern unit callee 0 ( v5 )
  unreachable
block 2
  ret u32 v3
";

/// A join-cell sample: the if-expression protocol of the frontend.
const SAMPLE_JOIN: &str = "\
tir 1
names 2
1: pick
2: x
structs 0
fns 1
fn 0 name 1 params 1 -> u32 effects 0x04 export
param v1: u32 name 2
blocks 5
block 0
  v3 = alloca u32 size 4 result_cell
  branch b1
block 1
  v4 = cmp_eq u32 v1, v1
  cond_branch v4 then b2 else b3
block 2
  v5 = const_int u32 7
  store v3, v5 offset 0 result_store
  branch b4
block 3
  v6 = const_int u32 9
  store v3, v6 offset 0 result_store
  branch b4
block 4
  v7 = load u32 v3 offset 0
  ret u32 v7
";

fn parse_ok(text: &str) -> crate::model::Module {
    let module = Parser::new(text).parse().expect("parse must succeed");
    let report = Verifier::new(&module).verify();
    assert!(
        report.is_ok(),
        "sample must verify, errors: {:?}",
        report.errors
    );
    module
}

fn parse_verify_err(text: &str) -> String {
    let module = Parser::new(text).parse().expect("parse must succeed");
    let report = Verifier::new(&module).verify();
    assert!(!report.is_ok(), "expected a verification error");
    report.errors[0].message.clone()
}

#[test]
fn parses_and_verifies_sample() {
    let module = parse_ok(SAMPLE);
    assert_eq!(module.functions.len(), 1);
    assert_eq!(module.functions[0].blocks.len(), 3);
    assert_eq!(module.name(1), "add");
    assert_eq!(module.functions[0].effects_mask, 0x04);
    let result_type = module
        .value_type(ValueId(3))
        .map(|t| module.types[t.0 as usize].kind)
        .expect("v3 has a type");
    assert_eq!(result_type, crate::model::TypeKind::U32);
    // The checked add defines both its result and its aux.
    assert!(matches!(
        module.value_def(ValueId(4)).map(|(_, d)| d),
        Some(ValueDef::Aux { .. })
    ));
}

#[test]
fn round_trips_through_text() {
    let module = parse_ok(SAMPLE);
    let text = print_module(&module);
    let reparsed = Parser::new(&text).parse().expect("reparse must succeed");
    assert_eq!(module, reparsed);
    let reprinted = print_module(&reparsed);
    assert_eq!(text, reprinted);
}

#[test]
fn round_trips_join_sample() {
    let module = parse_ok(SAMPLE_JOIN);
    let text = print_module(&module);
    let reparsed = Parser::new(&text).parse().expect("reparse");
    assert_eq!(module, reparsed);
}

#[test]
fn rejects_unknown_opcode() {
    let text = SAMPLE.replace("checked_add", "frobnicate");
    let error = Parser::new(&text).parse().expect_err("must fail");
    assert!(error.message.contains("frobnicate"), "{error}");
}

#[test]
fn rejects_missing_aux_on_checked_op() {
    let text = SAMPLE.replace(" aux v4", "");
    let error = Parser::new(&text).parse().expect_err("must fail");
    assert!(error.message.contains("aux"), "{error}");
}

#[test]
fn rejects_aux_on_plain_op() {
    let text = SAMPLE_JOIN.replace("v4 = cmp_eq u32 v1, v1", "v4 = cmp_eq u32 v1, v1 aux v8");
    let _ = Parser::new(&text).parse().is_err();
    // If accepted syntactically, the verifier rejects the aux on a
    // non-checked opcode.
    if let Ok(module) = Parser::new(&text).parse() {
        let report = Verifier::new(&module).verify();
        assert!(!report.is_ok());
    }
}

#[test]
fn rejects_undefined_operand() {
    let text = SAMPLE.replace(
        "cond_branch v4 then b1 else b2",
        "cond_branch v9 then b1 else b2",
    );
    let module = Parser::new(&text).parse().expect("parse succeeds");
    let report = Verifier::new(&module).verify();
    assert!(!report.is_ok(), "use of undefined v9 must fail");
    assert!(
        report.errors.iter().any(|e| e.message.contains("v9")),
        "{report:?}"
    );
}

#[test]
fn rejects_checked_site_without_aux_branch() {
    let text = "\
tir 1
names 1
1: f
structs 0
fns 1
fn 0 name 1 params 1 -> u32 effects 0x04 export
param v1: u32 name 0
blocks 1
block 0
  v3 = checked_add u32 v1, v1 aux v4
  ret u32 v3
";
    let error = parse_verify_err(text);
    assert!(error.contains("cond_branch on its aux"), "{error}");
}

#[test]
fn rejects_missing_panic_effect() {
    let text = SAMPLE.replace("effects 0x04", "effects 0x00");
    let error = parse_verify_err(&text);
    assert!(error.contains("panic effect"), "{error}");
}

#[test]
fn rejects_use_before_definition_in_block() {
    let text = "\
tir 1
names 1
1: f
structs 0
fns 1
fn 0 name 1 params 1 -> u32 effects 0x00 export
param v1: u32 name 0
blocks 1
block 0
  v3 = const_int u32 1
  v4 = bit_or u32 v5, v3
  v5 = const_int u32 2
  ret u32 v4
";
    let error = parse_verify_err(text);
    assert!(
        error.contains("precedes its definition") || error.contains("undefined"),
        "{error}"
    );
}

#[test]
fn rejects_dominance_violation() {
    let text = "\
tir 1
names 1
1: f
structs 0
fns 1
fn 0 name 1 params 1 -> u32 effects 0x00 export
param v1: u32 name 0
blocks 3
block 0
  v3 = const_int u32 1
  v5 = cmp_eq u32 v1, v3
  cond_branch v5 then b1 else b2
block 1
  v4 = const_int u32 2
  branch b2
block 2
  ret u32 v4
";
    let error = parse_verify_err(text);
    assert!(error.contains("does not dominate"), "{error}");
}

#[test]
fn rejects_join_cell_missing_store_on_edge() {
    let text = SAMPLE_JOIN.replace(
        "  v5 = const_int u32 7\n  store v3, v5 offset 0 result_store\n",
        "  v5 = const_int u32 7\n",
    );
    let error = parse_verify_err(&text);
    assert!(error.contains("join-cell store"), "{error}");
}

#[test]
fn rejects_result_cell_outside_entry_block() {
    let text = "\
tir 1
names 1
1: f
structs 0
fns 1
fn 0 name 1 params 1 -> u32 effects 0x00 export
param v1: u32 name 0
blocks 2
block 0
  branch b1
block 1
  v3 = alloca u32 size 4 result_cell
  unreachable
";
    let error = parse_verify_err(text);
    assert!(error.contains("entry block"), "{error}");
}

#[test]
fn rejects_instructions_after_terminator() {
    let text = SAMPLE_JOIN.replace(
        "  branch b4\nblock 4",
        "  branch b4\n  v9 = const_int u32 0\nblock 4",
    );
    let error = parse_verify_err(&text);
    assert!(error.contains("after the block terminator"), "{error}");
}

#[test]
fn rejects_branch_target_out_of_range() {
    let text = SAMPLE.replace(
        "cond_branch v4 then b1 else b2",
        "cond_branch v4 then b1 else b9",
    );
    let error = parse_verify_err(&text);
    assert!(error.contains("out of range"), "{error}");
}

#[test]
fn rejects_call_direct_out_of_range() {
    let text = "\
tir 1
names 1
1: f
structs 0
fns 1
fn 0 name 1 params 1 -> u32 effects 0x00 export
param v1: u32 name 0
blocks 1
block 0
  v3 = call_direct u32 callee 5 ( v1 )
  ret u32 v3
";
    let error = parse_verify_err(text);
    assert!(error.contains("out of range"), "{error}");
}

#[test]
fn rejects_panic_call_arity() {
    let text = SAMPLE.replace("( v5 )", "( )");
    let module = Parser::new(&text).parse().expect("parse succeeds");
    let report = Verifier::new(&module).verify();
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.message.contains("tether_panic")),
        "{report:?}"
    );
}

#[test]
fn rejects_duplicate_definition() {
    let text = SAMPLE_JOIN.replace("v4 = cmp_eq u32 v1, v1", "v1 = cmp_eq u32 v1, v1");
    let module = Parser::new(&text).parse().expect("parse succeeds");
    let report = Verifier::new(&module).verify();
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.message.contains("duplicate")),
        "{report:?}"
    );
}

#[test]
fn block_ids_are_dense() {
    let module = parse_ok(SAMPLE);
    for (index, block) in module.functions[0].blocks.iter().enumerate() {
        assert_eq!(
            block.id,
            BlockId(u32::try_from(index).expect("test index fits u32"))
        );
    }
}
