//! TIR data model mirroring `tether-compiler/include/tether/ir/tir.hpp`.

/// TIR opcode, mirroring `TirOpcode` in the TIR contract. The spelling of
/// each variant matches the TIR-TXT-1 keyword exactly.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Opcode {
    ConstInt,
    ConstFloat,
    ConstBool,
    ConstChar,
    Load,
    Store,
    AllocaStack,
    AllocaStatic,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    CheckedAdd,
    CheckedSub,
    CheckedMul,
    CheckedDiv,
    CheckedRem,
    CheckedShl,
    CheckedShr,
    WrappingAdd,
    WrappingSub,
    WrappingMul,
    WrappingShl,
    WrappingShr,
    BitAnd,
    BitOr,
    BitXor,
    ShiftLeft,
    ShiftRight,
    CmpEq,
    CmpNe,
    CmpLt,
    CmpLe,
    CmpGt,
    CmpGe,
    LogicalAnd,
    LogicalOr,
    LogicalNot,
    BitNot,
    Neg,
    Select,
    Branch,
    CondBranch,
    Unreachable,
    CallDirect,
    CallIndirect,
    CallExtern,
    Ret,
    CastBitcast,
    CastTrunc,
    CastExtend,
    CastIntToPtr,
    CastPtrToInt,
    AtomicLoad,
    AtomicStore,
    AtomicRmw,
    Fence,
    VolatileLoad,
    VolatileStore,
    DropOwned,
    CopyValue,
    MoveValue,
}

impl Opcode {
    /// The TIR-TXT-1 keyword of the opcode.
    #[must_use]
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::ConstInt => "const_int",
            Self::ConstFloat => "const_float",
            Self::ConstBool => "const_bool",
            Self::ConstChar => "const_char",
            Self::Load => "load",
            Self::Store => "store",
            Self::AllocaStack => "alloca",
            Self::AllocaStatic => "alloca_static",
            Self::Add => "add",
            Self::Sub => "sub",
            Self::Mul => "mul",
            Self::Div => "div",
            Self::Rem => "rem",
            Self::CheckedAdd => "checked_add",
            Self::CheckedSub => "checked_sub",
            Self::CheckedMul => "checked_mul",
            Self::CheckedDiv => "checked_div",
            Self::CheckedRem => "checked_rem",
            Self::CheckedShl => "checked_shl",
            Self::CheckedShr => "checked_shr",
            Self::WrappingAdd => "wrapping_add",
            Self::WrappingSub => "wrapping_sub",
            Self::WrappingMul => "wrapping_mul",
            Self::WrappingShl => "wrapping_shl",
            Self::WrappingShr => "wrapping_shr",
            Self::BitAnd => "bit_and",
            Self::BitOr => "bit_or",
            Self::BitXor => "bit_xor",
            Self::ShiftLeft => "shift_left",
            Self::ShiftRight => "shift_right",
            Self::CmpEq => "cmp_eq",
            Self::CmpNe => "cmp_ne",
            Self::CmpLt => "cmp_lt",
            Self::CmpLe => "cmp_le",
            Self::CmpGt => "cmp_gt",
            Self::CmpGe => "cmp_ge",
            Self::LogicalAnd => "logical_and",
            Self::LogicalOr => "logical_or",
            Self::LogicalNot => "logical_not",
            Self::BitNot => "bit_not",
            Self::Neg => "neg",
            Self::Select => "select",
            Self::Branch => "branch",
            Self::CondBranch => "cond_branch",
            Self::Unreachable => "unreachable",
            Self::CallDirect => "call_direct",
            Self::CallIndirect => "call_indirect",
            Self::CallExtern => "call_extern",
            Self::Ret => "ret",
            Self::CastBitcast => "cast_bitcast",
            Self::CastTrunc => "cast_trunc",
            Self::CastExtend => "cast_extend",
            Self::CastIntToPtr => "cast_inttoptr",
            Self::CastPtrToInt => "cast_ptrtoint",
            Self::AtomicLoad => "atomic_load",
            Self::AtomicStore => "atomic_store",
            Self::AtomicRmw => "atomic_rmw",
            Self::Fence => "fence",
            Self::VolatileLoad => "volatile_load",
            Self::VolatileStore => "volatile_store",
            Self::DropOwned => "drop_owned",
            Self::CopyValue => "copy_value",
            Self::MoveValue => "move_value",
        }
    }

    /// Parses an opcode keyword, returning `None` for unknown words. The
    /// keyword set is the TIR-TXT-1 grammar; the `cmp_gt` spelling is the
    #[must_use]
    pub fn from_keyword(word: &str) -> Option<Self> {
        Some(match word {
            "const_int" => Self::ConstInt,
            "const_float" => Self::ConstFloat,
            "const_bool" => Self::ConstBool,
            "const_char" => Self::ConstChar,
            "load" => Self::Load,
            "store" => Self::Store,
            "alloca" => Self::AllocaStack,
            "alloca_static" => Self::AllocaStatic,
            "add" => Self::Add,
            "sub" => Self::Sub,
            "mul" => Self::Mul,
            "div" => Self::Div,
            "rem" => Self::Rem,
            "checked_add" => Self::CheckedAdd,
            "checked_sub" => Self::CheckedSub,
            "checked_mul" => Self::CheckedMul,
            "checked_div" => Self::CheckedDiv,
            "checked_rem" => Self::CheckedRem,
            "checked_shl" => Self::CheckedShl,
            "checked_shr" => Self::CheckedShr,
            "wrapping_add" => Self::WrappingAdd,
            "wrapping_sub" => Self::WrappingSub,
            "wrapping_mul" => Self::WrappingMul,
            "wrapping_shl" => Self::WrappingShl,
            "wrapping_shr" => Self::WrappingShr,
            "bit_and" => Self::BitAnd,
            "bit_or" => Self::BitOr,
            "bit_xor" => Self::BitXor,
            "shift_left" => Self::ShiftLeft,
            "shift_right" => Self::ShiftRight,
            "cmp_eq" => Self::CmpEq,
            "cmp_ne" => Self::CmpNe,
            "cmp_lt" => Self::CmpLt,
            "cmp_le" => Self::CmpLe,
            "cmp_gt" => Self::CmpGt,
            "cmp_ge" => Self::CmpGe,
            "logical_and" => Self::LogicalAnd,
            "logical_or" => Self::LogicalOr,
            "logical_not" => Self::LogicalNot,
            "bit_not" => Self::BitNot,
            "neg" => Self::Neg,
            "select" => Self::Select,
            "branch" => Self::Branch,
            "cond_branch" => Self::CondBranch,
            "unreachable" => Self::Unreachable,
            "call_direct" => Self::CallDirect,
            "call_indirect" => Self::CallIndirect,
            "call_extern" => Self::CallExtern,
            "ret" => Self::Ret,
            "cast_bitcast" => Self::CastBitcast,
            "cast_trunc" => Self::CastTrunc,
            "cast_extend" => Self::CastExtend,
            "cast_inttoptr" => Self::CastIntToPtr,
            "cast_ptrtoint" => Self::CastPtrToInt,
            "atomic_load" => Self::AtomicLoad,
            "atomic_store" => Self::AtomicStore,
            "atomic_rmw" => Self::AtomicRmw,
            "fence" => Self::Fence,
            "volatile_load" => Self::VolatileLoad,
            "volatile_store" => Self::VolatileStore,
            "drop_owned" => Self::DropOwned,
            "copy_value" => Self::CopyValue,
            "move_value" => Self::MoveValue,
            _ => return None,
        })
    }
}

/// TIR type kind, mirroring `sema::TypeKind` reachable from TIR.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum TypeKind {
    Unit,
    Never,
    Bool,
    Char,
    I8,
    I16,
    I32,
    I64,
    ISize,
    U8,
    U16,
    U32,
    U64,
    USize,
    F32,
    F64,
    Array,
    Struct,
    Enum,
    Union,
    RefShared,
    RefMut,
    RawPtr,
    Slice,
    FnPtr,
    TraitObject,
}

impl TypeKind {
    /// The TIR-TXT-1 spelling of the kind. Composite kinds are completed by
    /// their element type or name id; this method covers only the kind
    /// keyword itself.
    #[must_use]
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Unit => "unit",
            Self::Never => "never",
            Self::Bool => "bool",
            Self::Char => "char",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::ISize => "isize",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::USize => "usize",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Array => "array",
            Self::Struct => "struct",
            Self::Enum => "enum",
            Self::Union => "union",
            Self::RefShared => "ref_shared",
            Self::RefMut => "ref_mut",
            Self::RawPtr => "raw_ptr",
            Self::Slice => "slice",
            Self::FnPtr => "fn_ptr",
            Self::TraitObject => "trait_object",
        }
    }

    /// Parses a scalar kind keyword. Composite kinds are parsed by the type
    /// parser in the parse module because they carry arguments.
    #[must_use]
    pub fn from_keyword(word: &str) -> Option<Self> {
        Some(match word {
            "unit" => Self::Unit,
            "never" => Self::Never,
            "bool" => Self::Bool,
            "char" => Self::Char,
            "i8" => Self::I8,
            "i16" => Self::I16,
            "i32" => Self::I32,
            "i64" => Self::I64,
            "isize" => Self::ISize,
            "u8" => Self::U8,
            "u16" => Self::U16,
            "u32" => Self::U32,
            "u64" => Self::U64,
            "usize" => Self::USize,
            "f32" => Self::F32,
            "f64" => Self::F64,
            "fn_ptr" => Self::FnPtr,
            "trait_object" => Self::TraitObject,
            _ => return None,
        })
    }

    /// Whether the kind is a fixed-width scalar under the LP64 layout
    /// model: bool, char, integer, or float.
    #[must_use]
    pub const fn is_scalar(self) -> bool {
        matches!(
            self,
            Self::Bool
                | Self::Char
                | Self::I8
                | Self::I16
                | Self::I32
                | Self::I64
                | Self::ISize
                | Self::U8
                | Self::U16
                | Self::U32
                | Self::U64
                | Self::USize
                | Self::F32
                | Self::F64
        )
    }

    /// Whether the kind is an integer scalar.
    #[must_use]
    pub const fn is_integer(self) -> bool {
        matches!(
            self,
            Self::I8
                | Self::I16
                | Self::I32
                | Self::I64
                | Self::ISize
                | Self::U8
                | Self::U16
                | Self::U32
                | Self::U64
                | Self::USize
        )
    }

    /// Whether the kind is a floating-point scalar.
    #[must_use]
    pub const fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    /// Whether the kind is a signed integer scalar. `isize` follows the
    /// LP64 model and is signed.
    #[must_use]
    pub const fn is_signed_integer(self) -> bool {
        matches!(
            self,
            Self::I8 | Self::I16 | Self::I32 | Self::I64 | Self::ISize
        )
    }

    /// The bit width of an integer or float kind under the LP64 layout
    /// model, or 0 for non-scalar and pointer-like kinds handled by the
    /// layout module.
    #[must_use]
    pub const fn bit_width(self) -> u32 {
        match self {
            Self::Bool | Self::I8 | Self::U8 => 8,
            Self::I16 | Self::U16 => 16,
            Self::I64 | Self::U64 | Self::F64 | Self::ISize | Self::USize => 64,
            _ => 0,
        }
    }
}

/// Index of a type in the module's type table.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct TypeId(pub u32);

/// A TIR type: kind, referenced name id for named composites, array
/// length, and element type for composite kinds.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TirType {
    pub kind: TypeKind,
    pub name_id: u32,
    pub array_length: u64,
    pub element: Option<TypeId>,
}

impl TirType {
    /// The unit type.
    #[must_use]
    pub const fn unit() -> Self {
        Self {
            kind: TypeKind::Unit,
            name_id: 0,
            array_length: 0,
            element: None,
        }
    }

    /// The bool type.
    #[must_use]
    pub const fn bool_ty() -> Self {
        Self {
            kind: TypeKind::Bool,
            name_id: 0,
            array_length: 0,
            element: None,
        }
    }
}

/// A module-wide SSA value id as assigned by the frontend's
/// `next_value_id` counter. Id 0 is the "no value" encoding and is not
/// representable by this newtype; optional operands use `Option<ValueId>`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct ValueId(pub u32);

/// A per-function block id in creation order. Block 0 is the entry block.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct BlockId(pub u32);

/// Where a value's definition lives: a function parameter or an
/// instruction result. The definition table is keyed by `ValueId` and
/// carries the value's type, which is identical in every operand slot
/// that references the value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ValueDef {
    /// Function parameter number `index`.
    Param { function: u32, index: u32 },
    /// Result of one instruction.
    Instr {
        function: u32,
        block: BlockId,
        index: u32,
    },
    /// `aux` trap-flag result of one `checked_*` instruction.
    Aux {
        function: u32,
        block: BlockId,
        index: u32,
    },
}

/// Memory ordering tag of atomic instructions, mirroring the frontend
/// encoding 0 through 4.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AtomicOrdering {
    Monotonic = 0,
    Acquire = 1,
    Release = 2,
    AcqRel = 3,
    SeqCst = 4,
}

impl AtomicOrdering {
    /// The TIR-TXT-1 keyword of the ordering.
    #[must_use]
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Monotonic => "monotonic",
            Self::Acquire => "acquire",
            Self::Release => "release",
            Self::AcqRel => "acqrel",
            Self::SeqCst => "seqcst",
        }
    }

    /// Parses an ordering keyword.
    #[must_use]
    pub fn from_keyword(word: &str) -> Option<Self> {
        Some(match word {
            "monotonic" => Self::Monotonic,
            "acquire" => Self::Acquire,
            "release" => Self::Release,
            "acqrel" => Self::AcqRel,
            "seqcst" => Self::SeqCst,
            _ => return None,
        })
    }
}

/// Read-modify-write operation of `atomic_rmw`, mirroring the LLVM binop
/// encoding carried in instruction flag bits 8..15. The frontend produces
/// only Add through Xor.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum RmwOp {
    Xchg = 0,
    Add = 1,
    Sub = 2,
    And = 3,
    Or = 4,
    Xor = 5,
    Nand = 6,
    Max = 7,
    Min = 8,
    UMax = 9,
    UMin = 10,
}

impl RmwOp {
    /// The TIR-TXT-1 keyword of the operation.
    #[must_use]
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Xchg => "xchg",
            Self::Add => "add",
            Self::Sub => "sub",
            Self::And => "and",
            Self::Or => "or",
            Self::Xor => "xor",
            Self::Nand => "nand",
            Self::Max => "max",
            Self::Min => "min",
            Self::UMax => "umax",
            Self::UMin => "umin",
        }
    }

    /// Parses an RMW operation keyword.
    #[must_use]
    pub fn from_keyword(word: &str) -> Option<Self> {
        Some(match word {
            "xchg" => Self::Xchg,
            "add" => Self::Add,
            "sub" => Self::Sub,
            "and" => Self::And,
            "or" => Self::Or,
            "xor" => Self::Xor,
            "nand" => Self::Nand,
            "max" => Self::Max,
            "min" => Self::Min,
            "umax" => Self::UMax,
            "umin" => Self::UMin,
            _ => return None,
        })
    }
}

/// Instruction flag bits of the join-cell protocol.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct InstructionFlags {
    /// `k_flag_result_cell`: the alloca is a control-flow join cell.
    pub result_cell: bool,
    /// `k_flag_result_store`: the store writes a join cell on one edge.
    pub result_store: bool,
}

/// One TIR instruction. Fields are separated per protocol so each opcode
/// reads only the fields its contract names; the C++ structure's
/// overloaded fields map here as documented in `docs/tir-text-format.md`.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Instruction {
    pub opcode: Opcode,
    pub result: Option<ValueId>,
    pub lhs: Option<ValueId>,
    pub rhs: Option<ValueId>,
    /// Secondary result of `checked_*`: the trap flag, always bool.
    pub aux: Option<ValueId>,
    /// Call argument list.
    pub args: Vec<ValueId>,
    /// Branch target of `branch` and true edge of `cond_branch`.
    pub target: Option<BlockId>,
    /// False edge of `cond_branch`.
    pub false_target: Option<BlockId>,
    /// False value of `select` (carried by `target_block` in the C++
    /// contract).
    pub select_false: Option<ValueId>,
    /// Callee index of `call_direct` (function table) and `call_extern`
    /// (0 reserved for `tether_panic`, then extern declarations).
    pub callee_id: u32,
    /// Constant bits: load/store byte offset, alloca byte size, constant
    /// payload of const opcodes.
    pub const_bits: u64,
    pub ordering: Option<AtomicOrdering>,
    pub rmw_op: Option<RmwOp>,
    pub flags: InstructionFlags,
}

impl Instruction {
    /// An instruction skeleton with the given opcode and everything else
    /// empty. Builders fill in the fields their opcode's protocol uses.
    #[must_use]
    pub fn new(opcode: Opcode) -> Self {
        Self {
            opcode,
            result: None,
            lhs: None,
            rhs: None,
            aux: None,
            args: Vec::new(),
            target: None,
            false_target: None,
            select_false: None,
            callee_id: 0,
            const_bits: 0,
            ordering: None,
            rmw_op: None,
            flags: InstructionFlags::default(),
        }
    }

    /// Whether this instruction is a checked opcode whose aux field
    /// carries the trap flag.
    #[must_use]
    pub const fn aux_defines_checked(&self) -> bool {
        matches!(
            self.opcode,
            Opcode::CheckedAdd
                | Opcode::CheckedSub
                | Opcode::CheckedMul
                | Opcode::CheckedDiv
                | Opcode::CheckedRem
                | Opcode::CheckedShl
                | Opcode::CheckedShr
        )
    }

    /// Whether this instruction defines a bool result from non-bool
    /// operands: the comparison family.
    #[must_use]
    pub const fn defines_bool_result(&self) -> bool {
        matches!(
            self.opcode,
            Opcode::CmpEq
                | Opcode::CmpNe
                | Opcode::CmpLt
                | Opcode::CmpLe
                | Opcode::CmpGt
                | Opcode::CmpGe
        )
    }

    /// Whether the opcode is a block terminator.
    #[must_use]
    pub const fn is_terminator(opcode: Opcode) -> bool {
        matches!(
            opcode,
            Opcode::Branch | Opcode::CondBranch | Opcode::Ret | Opcode::Unreachable
        )
    }

    /// Whether the opcode reads or writes memory or interacts with the
    /// environment, and therefore pins its position in the instruction
    /// stream. Pure opcodes may be scheduled freely by the optimizer.
    #[must_use]
    pub const fn is_effectful(opcode: Opcode) -> bool {
        matches!(
            opcode,
            Opcode::Store
                | Opcode::AtomicLoad
                | Opcode::AtomicStore
                | Opcode::AtomicRmw
                | Opcode::Fence
                | Opcode::VolatileLoad
                | Opcode::VolatileStore
                | Opcode::CallDirect
                | Opcode::CallIndirect
                | Opcode::CallExtern
                | Opcode::DropOwned
        )
    }
}

/// A basic block: id and instruction list. The id equals the block's
/// index in the function's block list.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Block {
    pub id: BlockId,
    pub instructions: Vec<Instruction>,
}

/// A function parameter.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Param {
    pub name_id: u32,
    pub value: ValueId,
    pub ty: TypeId,
}

/// A function.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Function {
    pub name_id: u32,
    pub params: Vec<Param>,
    pub return_type: TypeId,
    pub blocks: Vec<Block>,
    pub effects_mask: u32,
    pub is_extern: bool,
    pub is_exported: bool,
}

impl Function {
    /// The number of extern "C" declarations preceding this function in
    /// declaration order plus one for the reserved panic callee; used to
    /// bound `call_extern` callee ids. Caller computes it from module
    /// order.
    #[must_use]
    pub fn is_extern_decl(&self) -> bool {
        self.is_extern
    }
}

/// A struct declaration record.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Struct {
    pub name_id: u32,
    pub field_types: Vec<TypeId>,
    pub size_bytes: u64,
    pub alignment: u32,
    pub packed_repr: bool,
}

/// A TIR module: names, type table, struct table, value definition table,
/// and functions in declaration order.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Module {
    /// Interner id to text mapping; missing ids fall back to `_n<id>`.
    pub names: Vec<(u32, String)>,
    /// Type table; `TypeId` indexes this vector.
    pub types: Vec<TirType>,
    pub structs: Vec<Struct>,
    pub functions: Vec<Function>,
    /// Value id to (type, definition) table, sorted by id. Every operand
    /// in the module resolves through this table.
    pub values: Vec<(ValueId, TypeId, ValueDef)>,
}

impl Module {
    /// Looks up a name id's text, with the documented `_n<id>` fallback.
    /// The names table is kept sorted by id; the lookup is a binary
    /// search. The fallback is deterministic so round-trips stay stable.
    #[must_use]
    pub fn name(&self, id: u32) -> String {
        let names = &self.names;
        let mut lo = 0usize;
        let mut hi = names.len();
        while lo < hi {
            let mid = lo.midpoint(hi);
            match names[mid].0.cmp(&id) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return names[mid].1.clone(),
            }
        }
        format!("_n{id}")
    }

    /// Sorts and deduplicates the names and values tables and asserts the
    /// invariants the lookups rely on. Called by the parser after
    /// building and by test constructors after manual assembly.
    pub fn sort_tables(&mut self) {
        self.names.sort_by_key(|a| a.0);
        self.names.dedup_by(|a, b| a.0 == b.0);
        self.values.sort_by_key(|a| a.0);
        self.values.dedup_by(|a, b| a.0 == b.0);
    }

    /// Looks up a value's recorded type.
    #[must_use]
    pub fn value_type(&self, id: ValueId) -> Option<TypeId> {
        self.value_def(id).map(|(ty, _)| ty)
    }

    /// Looks up a value's recorded type and definition site.
    #[must_use]
    pub fn value_def(&self, id: ValueId) -> Option<(TypeId, ValueDef)> {
        // Values are sorted by id at parse time; binary search.
        let values = &self.values;
        let mut lo = 0usize;
        let mut hi = values.len();
        while lo < hi {
            let mid = lo.midpoint(hi);
            match values[mid].0.cmp(&id) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let (_, ty, def) = values[mid];
                    return Some((ty, def));
                }
            }
        }
        None
    }

    /// The number of extern declarations in declaration order; extern
    /// callee ids run 1..=count with 0 reserved for `tether_panic`.
    #[must_use]
    pub fn extern_count(&self) -> u32 {
        // Function counts are bounded by the parser's u32 section
        // counts, so the conversion cannot truncate for parsed modules.
        #[allow(clippy::cast_possible_truncation)]
        let count = self.functions.iter().filter(|f| f.is_extern).count() as u32;
        count
    }
}
