//! TIR-TXT-1 printer.
//!
//! # How It Works
//!
//! Prints a [`Module`] in the format defined by
//! `docs/tir-text-format.md`. The output is deterministic: tables are
//! emitted in sorted order, instructions in block order, and every
//! field that the format names is always written, so equal modules
//! print equal text and the text round-trips through the parser.
//! Instruction printing dispatches on the opcode to one per-family
//! method.
//!
//! # Performance
//!
//! One pass over the module building one output string. Writing into
//! `String` cannot fail: its `core::fmt::Write` implementation is
//! infallible, and allocation failure aborts the process under the
//! standard library's default allocation error handler, which is the
//! documented behavior for this cold path.

use std::fmt::Write as _;

use crate::model::{Instruction, Module, Opcode, TypeId, TypeKind, ValueId};

/// Prints the module to a TIR-TXT-1 string.
#[must_use]
pub fn print_module(module: &Module) -> String {
    let mut out = String::with_capacity(4096);
    out.push_str("tir 1\n");

    let _ = writeln!(out, "names {}", module.names.len());
    for (id, text) in &module.names {
        let _ = writeln!(out, "{id}: {text}");
    }

    let _ = writeln!(out, "structs {}", module.structs.len());
    for (index, s) in module.structs.iter().enumerate() {
        let _ = writeln!(
            out,
            "struct {index} name {} size {} align {} repr {} fields {}",
            s.name_id,
            s.size_bytes,
            s.alignment,
            if s.packed_repr { "packed" } else { "natural" },
            s.field_types.len()
        );
        for field in &s.field_types {
            let ty = print_type(module, *field);
            let _ = writeln!(out, "  {ty}");
        }
    }

    let _ = writeln!(out, "fns {}", module.functions.len());
    for (function_index, function) in module.functions.iter().enumerate() {
        let _ = write!(
            out,
            "fn {function_index} name {} params {} -> {} effects 0x{:02x}",
            function.name_id,
            function.params.len(),
            print_type(module, function.return_type),
            function.effects_mask
        );
        if function.is_extern {
            out.push_str(" extern");
        }
        if function.is_exported {
            out.push_str(" export");
        }
        out.push('\n');
        for param in &function.params {
            let _ = writeln!(
                out,
                "param v{}: {} name {}",
                param.value.0,
                print_type(module, param.ty),
                param.name_id
            );
        }
        let _ = writeln!(out, "blocks {}", function.blocks.len());
        for block in &function.blocks {
            let _ = writeln!(out, "block {}", block.id.0);
            for instruction in &block.instructions {
                print_instruction(module, &mut out, instruction);
            }
        }
    }
    out
}

/// The type of a value as text; a missing definition prints the
/// placeholder `unit` so malformed modules still produce parseable
/// diagnostics.
fn value_type_text(module: &Module, value: Option<ValueId>) -> String {
    value
        .and_then(|v| module.value_type(v))
        .map_or_else(|| "unit".to_string(), |t| print_type(module, t))
}

fn value(value: Option<ValueId>) -> String {
    match value {
        Some(v) => format!("v{}", v.0),
        None => "v0".to_string(),
    }
}

fn print_type(module: &Module, id: TypeId) -> String {
    let ty = &module.types[id.0 as usize];
    match ty.kind {
        TypeKind::Struct | TypeKind::Enum | TypeKind::Union => {
            format!("{} {}", ty.kind.keyword(), ty.name_id)
        }
        TypeKind::Array => {
            let element = ty
                .element
                .map_or_else(|| "unit".to_string(), |e| print_type(module, e));
            format!("array {} {element}", ty.array_length)
        }
        TypeKind::RefShared | TypeKind::RefMut | TypeKind::RawPtr | TypeKind::Slice => {
            let element = ty
                .element
                .map_or_else(|| "unit".to_string(), |e| print_type(module, e));
            format!("{} {element}", ty.kind.keyword())
        }
        _ => ty.kind.keyword().to_string(),
    }
}

fn print_instruction(module: &Module, out: &mut String, instruction: &Instruction) {
    let mut line = String::with_capacity(48);
    if let Some(result) = instruction.result {
        let _ = write!(line, "v{} = ", result.0);
    }
    match instruction.opcode {
        Opcode::ConstInt
        | Opcode::ConstChar
        | Opcode::ConstFloat
        | Opcode::ConstBool
        | Opcode::Load
        | Opcode::AtomicLoad
        | Opcode::VolatileLoad
        | Opcode::AllocaStack
        | Opcode::AllocaStatic
        | Opcode::CallDirect
        | Opcode::CallExtern
        | Opcode::CallIndirect
        | Opcode::AtomicRmw
        | Opcode::CastBitcast
        | Opcode::CastTrunc
        | Opcode::CastExtend
        | Opcode::CastIntToPtr
        | Opcode::CastPtrToInt
        | Opcode::CopyValue
        | Opcode::MoveValue
        | Opcode::DropOwned => print_typed_value_instruction(module, &mut line, instruction),
        Opcode::Store | Opcode::AtomicStore | Opcode::VolatileStore => {
            print_store(&mut line, instruction);
        }
        Opcode::Add
        | Opcode::Sub
        | Opcode::Mul
        | Opcode::Div
        | Opcode::Rem
        | Opcode::WrappingAdd
        | Opcode::WrappingSub
        | Opcode::WrappingMul
        | Opcode::WrappingShl
        | Opcode::WrappingShr
        | Opcode::BitAnd
        | Opcode::BitOr
        | Opcode::BitXor
        | Opcode::ShiftLeft
        | Opcode::ShiftRight
        | Opcode::CheckedAdd
        | Opcode::CheckedSub
        | Opcode::CheckedMul
        | Opcode::CheckedDiv
        | Opcode::CheckedRem
        | Opcode::CheckedShl
        | Opcode::CheckedShr => print_binary(module, &mut line, instruction),
        Opcode::CmpEq
        | Opcode::CmpNe
        | Opcode::CmpLt
        | Opcode::CmpLe
        | Opcode::CmpGt
        | Opcode::CmpGe => print_comparison(module, &mut line, instruction),
        Opcode::LogicalAnd | Opcode::LogicalOr | Opcode::LogicalNot => {
            print_logical(&mut line, instruction);
        }
        Opcode::BitNot | Opcode::Neg => print_unary(module, &mut line, instruction),
        Opcode::Select => print_select(module, &mut line, instruction),
        Opcode::Branch | Opcode::CondBranch | Opcode::Unreachable | Opcode::Ret => {
            print_control(module, &mut line, instruction);
        }
        Opcode::Fence => {
            let _ = write!(line, "fence ordering {}", ordering_keyword(instruction));
        }
    }
    let _ = writeln!(out, "{line}");
}

/// Prints an instruction whose grammar is `opcode <type> ...`: constants,
/// loads, allocas, calls, casts, RMW, and ownership markers.
fn print_typed_value_instruction(module: &Module, line: &mut String, instruction: &Instruction) {
    let result_type = value_type_text(module, instruction.result);
    match instruction.opcode {
        Opcode::ConstInt | Opcode::ConstChar => {
            let _ = write!(
                line,
                "{} {result_type} {}",
                instruction.opcode.keyword(),
                instruction.const_bits
            );
        }
        Opcode::ConstFloat => {
            let _ = write!(
                line,
                "{} {result_type} 0x{:016x}",
                instruction.opcode.keyword(),
                instruction.const_bits
            );
        }
        Opcode::ConstBool => {
            let _ = write!(
                line,
                "{} {}",
                instruction.opcode.keyword(),
                if instruction.const_bits != 0 {
                    "true"
                } else {
                    "false"
                }
            );
        }
        Opcode::Load => {
            let _ = write!(
                line,
                "load {result_type} {} offset {}",
                value(instruction.lhs),
                instruction.const_bits
            );
        }
        Opcode::AtomicLoad => {
            let _ = write!(
                line,
                "atomic_load {result_type} {} ordering {}",
                value(instruction.lhs),
                ordering_keyword(instruction)
            );
        }
        Opcode::VolatileLoad => {
            let _ = write!(
                line,
                "volatile_load {result_type} {}",
                value(instruction.lhs)
            );
        }
        Opcode::AllocaStack | Opcode::AllocaStatic => {
            print_alloca(line, &result_type, instruction);
        }
        Opcode::CallDirect | Opcode::CallExtern => {
            print_call(line, &result_type, instruction);
        }
        Opcode::CallIndirect => {
            // A void indirect call prints the void spelling; the
            // typed spelling without a result prefix would not
            // reparse.
            let call_kind = if instruction.result.is_some() {
                result_type.as_str()
            } else {
                "void"
            };
            let _ = write!(
                line,
                "call_indirect {call_kind} fn {}",
                value(instruction.lhs)
            );
        }
        Opcode::AtomicRmw => {
            let _ = write!(
                line,
                "atomic_rmw {result_type} op {} {}, {} ordering {}",
                instruction
                    .rmw_op
                    .map_or("add", crate::model::RmwOp::keyword),
                value(instruction.lhs),
                value(instruction.rhs),
                ordering_keyword(instruction)
            );
        }
        Opcode::CastBitcast
        | Opcode::CastTrunc
        | Opcode::CastExtend
        | Opcode::CastIntToPtr
        | Opcode::CastPtrToInt
        | Opcode::CopyValue
        | Opcode::MoveValue => {
            let _ = write!(
                line,
                "{} {result_type} {}",
                instruction.opcode.keyword(),
                value(instruction.lhs)
            );
        }
        Opcode::DropOwned => {
            // The grammar carries no type token for drop_owned; the
            // typed spelling would not reparse.
            let _ = write!(
                line,
                "{} {}",
                instruction.opcode.keyword(),
                value(instruction.lhs)
            );
        }
        _ => unreachable!("typed-value family covers these opcodes"),
    }
}

/// Prints an alloca with its cell size and optional result-cell flag.
fn print_alloca(line: &mut String, result_type: &str, instruction: &Instruction) {
    let _ = write!(
        line,
        "{} {result_type} size {}",
        instruction.opcode.keyword(),
        instruction.const_bits
    );
    if instruction.flags.result_cell {
        line.push_str(" result_cell");
    }
}

/// Prints a call: result-typed when a result exists, `void` otherwise,
/// then the parenthesized argument list.
fn print_call(line: &mut String, result_type: &str, instruction: &Instruction) {
    let call_kind = if instruction.result.is_some() {
        result_type
    } else {
        "void"
    };
    let _ = write!(
        line,
        "{} {call_kind} callee {} ( ",
        instruction.opcode.keyword(),
        instruction.callee_id
    );
    for (index, arg) in instruction.args.iter().enumerate() {
        if index > 0 {
            line.push_str(", ");
        }
        let _ = write!(line, "v{}", arg.0);
    }
    line.push_str(" )");
}

fn print_store(line: &mut String, instruction: &Instruction) {
    match instruction.opcode {
        Opcode::Store => {
            let _ = write!(
                line,
                "store {}, {} offset {}",
                value(instruction.lhs),
                value(instruction.rhs),
                instruction.const_bits
            );
            if instruction.flags.result_store {
                line.push_str(" result_store");
            }
        }
        Opcode::AtomicStore => {
            let _ = write!(
                line,
                "atomic_store {}, {} ordering {}",
                value(instruction.lhs),
                value(instruction.rhs),
                ordering_keyword(instruction)
            );
        }
        Opcode::VolatileStore => {
            let _ = write!(
                line,
                "volatile_store {}, {}",
                value(instruction.lhs),
                value(instruction.rhs)
            );
        }
        _ => unreachable!("store family covers these opcodes"),
    }
}

fn print_binary(module: &Module, line: &mut String, instruction: &Instruction) {
    let _ = write!(
        line,
        "{} {} {}, {}",
        instruction.opcode.keyword(),
        value_type_text(module, instruction.result),
        value(instruction.lhs),
        value(instruction.rhs)
    );
    if let Some(aux) = instruction.aux {
        let _ = write!(line, " aux v{}", aux.0);
    }
}

fn print_comparison(module: &Module, line: &mut String, instruction: &Instruction) {
    // The comparison operand type is the left operand's type.
    let _ = write!(
        line,
        "{} {} {}, {}",
        instruction.opcode.keyword(),
        value_type_text(module, instruction.lhs),
        value(instruction.lhs),
        value(instruction.rhs)
    );
}

fn print_logical(line: &mut String, instruction: &Instruction) {
    if instruction.opcode == Opcode::LogicalNot {
        let _ = write!(line, "logical_not {}", value(instruction.lhs));
    } else {
        let _ = write!(
            line,
            "{} {}, {}",
            instruction.opcode.keyword(),
            value(instruction.lhs),
            value(instruction.rhs)
        );
    }
}

fn print_unary(module: &Module, line: &mut String, instruction: &Instruction) {
    let _ = write!(
        line,
        "{} {} {}",
        instruction.opcode.keyword(),
        value_type_text(module, instruction.result),
        value(instruction.lhs)
    );
}

fn print_select(module: &Module, line: &mut String, instruction: &Instruction) {
    let _ = write!(
        line,
        "select {} cond {}, t {}, f {}",
        value_type_text(module, instruction.result),
        value(instruction.lhs),
        value(instruction.rhs),
        value(instruction.select_false)
    );
}

fn print_control(module: &Module, line: &mut String, instruction: &Instruction) {
    match instruction.opcode {
        Opcode::Branch => {
            let _ = write!(line, "branch b{}", instruction.target.map_or(0, |b| b.0));
        }
        Opcode::CondBranch => {
            let _ = write!(
                line,
                "cond_branch {} then b{} else b{}",
                value(instruction.lhs),
                instruction.target.map_or(0, |b| b.0),
                instruction.false_target.map_or(0, |b| b.0)
            );
        }
        Opcode::Ret => {
            if let Some(arg) = instruction.args.first() {
                let _ = write!(
                    line,
                    "ret {} v{}",
                    value_type_text(module, Some(*arg)),
                    arg.0
                );
            } else {
                line.push_str("ret");
            }
        }
        Opcode::Unreachable => line.push_str("unreachable"),
        _ => unreachable!("control family covers these opcodes"),
    }
}

fn ordering_keyword(instruction: &Instruction) -> &'static str {
    instruction.ordering.map_or("monotonic", |o| o.keyword())
}
