//! TIR module verifier.
//!
//! # How It Works
//!
//! The verifier runs four passes over a [`Module`].
//!
//! 1. A shape pass checks each instruction against its opcode's operand
//!    grammar: which fields are present, their types, and flag legality.
//! 2. A block pass checks control-flow integrity: exactly one trailing
//!    terminator per block, branch targets in range, return types
//!    matching the function signature, and the checked-site and
//!    join-cell protocols.
//! 3. A dominance pass computes dominators over reachable blocks and
//!    checks that every operand use is preceded by its definition in
//!    program order and dominated by its definition's block.
//! 4. A table pass checks definition uniqueness and callee resolution.
//!
//! # Why It Works
//!
//! Every check mirrors a documented invariant of the TIR contract in
//! `tether-compiler/include/tether/ir/tir.hpp`: the checked-arithmetic
//! aux protocol, the join-cell store coverage rule, the reserved
//! callee ids, and the frontend's def-before-use construction. A module
//! that passes verification has the properties the optimizer's rules
//! rely on.
//!
//! # Errors
//!
//! [`VerifyError`] names the function, block, and value of the first
//! violation found; the report collects every violation. Out-of-range
//! branch targets are reported by the block pass, and later passes
//! skip those edges so they cannot index out of bounds.
//!
//! # Performance
//!
//! O(instructions) for shape and block passes, O(blocks * edges) for
//! dominance (iterative dataflow with reverse postorder), and
//! O(values + instructions) for table checks. The verifier allocates
//! its scratch structures up front from the module's counts; it is a
//! cold, one-shot pass per module load.

use std::collections::BTreeSet;

use crate::model::{BlockId, Instruction, Module, Opcode, TypeKind, ValueDef, ValueId};

/// The panic effect bit of the effects mask (bit 2).
const PANIC_EFFECT_BIT: u32 = 1 << 2;

/// A verification failure naming the location of the violation.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct VerifyError {
    /// Function index the failure was found in.
    pub function: u32,
    /// Block id the failure was found in, when block-scoped.
    pub block: Option<u32>,
    /// Message naming the failed check.
    pub message: String,
}

impl std::fmt::Display for VerifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.block {
            Some(block) => {
                write!(f, "fn {} block {}: {}", self.function, block, self.message)
            }
            None => write!(f, "fn {}: {}", self.function, self.message),
        }
    }
}

impl std::error::Error for VerifyError {}

/// Dominance-related verification failures, reported separately so the
/// caller can name the value involved.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DominanceError {
    /// Function index.
    pub function: u32,
    /// Block id of the failing use.
    pub block: u32,
    /// The value whose use failed the dominance check.
    pub value: ValueId,
    /// Message naming the failed check.
    pub message: String,
}

/// Join-cell protocol failures, reported with the cell involved.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct JoinCellError {
    /// Function index.
    pub function: u32,
    /// The join cell whose protocol check failed.
    pub cell: ValueId,
    /// Message naming the failed check.
    pub message: String,
}

/// The outcome of a verification run.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct VerifyReport {
    /// Every violation found, in discovery order.
    pub errors: Vec<VerifyError>,
}

impl VerifyReport {
    /// Whether the module passed every check.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// The module verifier. One instance verifies one module.
pub struct Verifier<'m> {
    module: &'m Module,
    errors: Vec<VerifyError>,
}

impl<'m> Verifier<'m> {
    /// Creates a verifier for the module.
    #[must_use]
    pub fn new(module: &'m Module) -> Self {
        Self {
            module,
            errors: Vec::new(),
        }
    }

    /// Runs every verification pass and returns the report.
    ///
    /// The function loop uses checked index conversion: modules larger
    /// than the format's `u32` address space cannot be produced by the
    /// parser and are rejected up front.
    #[must_use]
    pub fn verify(mut self) -> VerifyReport {
        if self.module.functions.len() > u32::MAX as usize {
            self.errors.push(VerifyError {
                function: 0,
                block: None,
                message: "module has more functions than the format addresses".to_string(),
            });
            return VerifyReport {
                errors: self.errors,
            };
        }
        // Bounded by the check above; the loop counter is a table index.
        #[allow(clippy::cast_possible_truncation)]
        for function_index in 0..self.module.functions.len() as u32 {
            self.verify_function(function_index);
        }
        self.check_module_definitions();
        VerifyReport {
            errors: self.errors,
        }
    }

    fn fail(&mut self, function: u32, block: Option<u32>, message: String) {
        self.errors.push(VerifyError {
            function,
            block,
            message,
        });
    }

    fn verify_function(&mut self, function_index: u32) {
        let function = &self.module.functions[function_index as usize];
        for block in &function.blocks {
            for instruction in &block.instructions {
                self.check_shape(function_index, block.id, instruction);
            }
            self.check_block(function_index, block.id);
        }
        if !function.is_extern && function.blocks.is_empty() {
            self.fail(
                function_index,
                None,
                "non-extern function has no blocks".to_string(),
            );
        }
        // A function with blocks follows the protocols whether or not
        // it is declared extern; extern bodies are unusual but the
        // parser accepts them.
        if !function.blocks.is_empty() {
            self.check_join_cells(function_index);
            self.check_dominance(function_index);
        }
    }

    /// Checks that each value id is defined at most once across the
    /// whole module: the values table is module-scoped, so a reuse
    /// across functions would silently point every lookup at the
    /// first definition.
    fn check_module_definitions(&mut self) {
        let mut defined: BTreeSet<ValueId> = BTreeSet::new();
        for (function_index, function) in self.module.functions.iter().enumerate() {
            for param in &function.params {
                if !defined.insert(param.value) {
                    self.fail(
                        u32::try_from(function_index)
                            .expect("bounded by the module function table"),
                        None,
                        format!("duplicate definition of v{}", param.value.0),
                    );
                }
            }
            for block in &function.blocks {
                for value in block.instructions.iter().flat_map(|i| [i.result, i.aux]) {
                    if let Some(value) = value
                        && !defined.insert(value)
                    {
                        self.fail(
                            u32::try_from(function_index)
                                .expect("bounded by the module function table"),
                            Some(block.id.0),
                            format!("duplicate definition of v{}", value.0),
                        );
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Shape pass.
    // ------------------------------------------------------------------

    /// The recorded type kind of a value, or `None` when undefined.
    fn kind_of(&self, value: Option<ValueId>) -> Option<TypeKind> {
        value
            .and_then(|id| self.module.value_type(id))
            .map(|t| self.module.types[t.0 as usize].kind)
    }

    /// Checks one instruction against its opcode's operand grammar and
    /// type rules, dispatching to per-family checks.
    fn check_shape(&mut self, function: u32, block: BlockId, instruction: &Instruction) {
        self.check_aux_protocol(function, block, instruction);
        match instruction.opcode {
            Opcode::ConstInt | Opcode::ConstChar | Opcode::ConstFloat | Opcode::ConstBool => {
                self.check_const_shape(function, block, instruction);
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
            | Opcode::CheckedShr => {
                self.check_arith_shape(function, block, instruction);
            }
            Opcode::CmpEq
            | Opcode::CmpNe
            | Opcode::CmpLt
            | Opcode::CmpLe
            | Opcode::CmpGt
            | Opcode::CmpGe => {
                self.check_compare_shape(function, block, instruction);
            }
            Opcode::LogicalAnd | Opcode::LogicalOr | Opcode::LogicalNot => {
                self.check_logical_shape(function, block, instruction);
            }
            Opcode::Select => {
                self.check_select_shape(function, block, instruction);
            }
            Opcode::CondBranch => {
                self.check_cond_branch_shape(function, block, instruction);
            }
            Opcode::CallDirect | Opcode::CallExtern | Opcode::CallIndirect => {
                self.check_call_shape(function, block, instruction);
            }
            Opcode::Ret => {
                self.check_ret_shape(function, block, instruction);
            }
            Opcode::Store => {
                self.check_store_shape(function, block, instruction);
            }
            _ => {}
        }
        for used in instruction_uses(instruction) {
            if self.module.value_def(used).is_none() {
                self.fail(
                    function,
                    Some(block.0),
                    format!("operand v{} is undefined", used.0),
                );
            }
        }
    }

    /// Checks the checked-arithmetic aux protocol: aux present exactly on
    /// `checked_*`, bool-typed, and covered by the panic effect.
    fn check_aux_protocol(&mut self, function: u32, block: BlockId, instruction: &Instruction) {
        if instruction.aux_defines_checked() {
            if instruction.aux.is_none() {
                self.fail(
                    function,
                    Some(block.0),
                    format!("{} must define an aux flag", instruction.opcode.keyword()),
                );
            }
            if self.kind_of(instruction.aux) != Some(TypeKind::Bool) {
                self.fail(
                    function,
                    Some(block.0),
                    "checked aux must be bool".to_string(),
                );
            }
            if self.module.functions[function as usize].effects_mask & PANIC_EFFECT_BIT == 0 {
                self.fail(
                    function,
                    Some(block.0),
                    "checked site requires the panic effect".to_string(),
                );
            }
        } else if instruction.aux.is_some() {
            self.fail(
                function,
                Some(block.0),
                format!(
                    "{} must not carry an aux flag",
                    instruction.opcode.keyword()
                ),
            );
        }
    }

    fn check_const_shape(&mut self, function: u32, block: BlockId, instruction: &Instruction) {
        let kind = self.kind_of(instruction.result);
        let ok = match instruction.opcode {
            Opcode::ConstInt => matches!(kind, Some(k) if k.is_integer() || k == TypeKind::Char),
            Opcode::ConstChar => kind == Some(TypeKind::Char),
            Opcode::ConstFloat => matches!(kind, Some(TypeKind::F32 | TypeKind::F64)),
            Opcode::ConstBool => kind == Some(TypeKind::Bool),
            _ => unreachable!("const family covers const opcodes"),
        };
        if !ok {
            self.fail(
                function,
                Some(block.0),
                format!(
                    "{} defines a value of the wrong type",
                    instruction.opcode.keyword()
                ),
            );
        }
    }

    fn check_arith_shape(&mut self, function: u32, block: BlockId, instruction: &Instruction) {
        let opcode = instruction.opcode;
        if instruction.result.is_none() || instruction.lhs.is_none() || instruction.rhs.is_none() {
            self.fail(
                function,
                Some(block.0),
                format!("{} requires result and two operands", opcode.keyword()),
            );
        }
        let kind = self.kind_of(instruction.result);
        let is_float_opcode = matches!(
            opcode,
            Opcode::Add | Opcode::Sub | Opcode::Mul | Opcode::Div | Opcode::Rem
        );
        let ok = if is_float_opcode {
            matches!(kind, Some(k) if k.is_float())
        } else {
            matches!(kind, Some(k) if k.is_integer())
        };
        if !ok {
            self.fail(
                function,
                Some(block.0),
                format!("{} requires the declared operand kind", opcode.keyword()),
            );
        }
        // The operands carry the same kind as the result; the
        // evaluator reads the result's kind, so a mismatch would run
        // (say) float semantics over integer-typed operands.
        if self.kind_of(instruction.lhs) != kind || self.kind_of(instruction.rhs) != kind {
            self.fail(
                function,
                Some(block.0),
                format!("{} operands must share the result's type", opcode.keyword()),
            );
        }
    }

    fn check_compare_shape(&mut self, function: u32, block: BlockId, instruction: &Instruction) {
        if self.kind_of(instruction.result) != Some(TypeKind::Bool) {
            self.fail(
                function,
                Some(block.0),
                "comparison must define bool".to_string(),
            );
        }
        if self.kind_of(instruction.lhs).is_none()
            || self.kind_of(instruction.lhs) != self.kind_of(instruction.rhs)
        {
            self.fail(
                function,
                Some(block.0),
                "comparison operands must share a type".to_string(),
            );
        }
    }

    fn check_logical_shape(&mut self, function: u32, block: BlockId, instruction: &Instruction) {
        let all_bool = self.kind_of(instruction.result) == Some(TypeKind::Bool)
            && self.kind_of(instruction.lhs) == Some(TypeKind::Bool)
            && (instruction.opcode == Opcode::LogicalNot
                || self.kind_of(instruction.rhs) == Some(TypeKind::Bool));
        if !all_bool {
            self.fail(
                function,
                Some(block.0),
                "logical opcodes operate on bool".to_string(),
            );
        }
    }

    fn check_select_shape(&mut self, function: u32, block: BlockId, instruction: &Instruction) {
        if self.kind_of(instruction.lhs) != Some(TypeKind::Bool) {
            self.fail(
                function,
                Some(block.0),
                "select condition must be bool".to_string(),
            );
        }
        let result = self.kind_of(instruction.result);
        if instruction.rhs.is_none()
            || self.kind_of(instruction.rhs) != result
            || self.kind_of(instruction.select_false) != result
        {
            self.fail(
                function,
                Some(block.0),
                "select values must share the result type".to_string(),
            );
        }
    }

    fn check_cond_branch_shape(
        &mut self,
        function: u32,
        block: BlockId,
        instruction: &Instruction,
    ) {
        if self.kind_of(instruction.lhs) != Some(TypeKind::Bool) {
            self.fail(
                function,
                Some(block.0),
                "cond_branch condition must be bool".to_string(),
            );
        }
    }

    fn check_call_shape(&mut self, function: u32, block: BlockId, instruction: &Instruction) {
        match instruction.opcode {
            Opcode::CallDirect => {
                let callee = instruction.callee_id as usize;
                if callee >= self.module.functions.len() {
                    self.fail(
                        function,
                        Some(block.0),
                        format!("call_direct callee {callee} out of range"),
                    );
                }
            }
            Opcode::CallExtern => {
                if instruction.callee_id == 0 {
                    if instruction.args.len() != 1 {
                        self.fail(
                            function,
                            Some(block.0),
                            "tether_panic takes exactly one argument".to_string(),
                        );
                    }
                } else if instruction.callee_id > self.module.extern_count() {
                    self.fail(
                        function,
                        Some(block.0),
                        format!("call_extern callee {} out of range", instruction.callee_id),
                    );
                }
            }
            Opcode::CallIndirect => {
                if self.kind_of(instruction.lhs) != Some(TypeKind::FnPtr) {
                    self.fail(
                        function,
                        Some(block.0),
                        "call_indirect callee must be a fn_ptr value".to_string(),
                    );
                }
            }
            _ => unreachable!("call family covers call opcodes"),
        }
    }

    fn check_ret_shape(&mut self, function: u32, block: BlockId, instruction: &Instruction) {
        let return_kind =
            self.module.types[self.module.functions[function as usize].return_type.0 as usize].kind;
        match (instruction.args.first(), return_kind) {
            (None, TypeKind::Unit) => {}
            (None, _) => {
                self.fail(
                    function,
                    Some(block.0),
                    "ret without a value in a non-unit function".to_string(),
                );
            }
            (Some(value), _) => {
                let Some(kind) = self.kind_of(Some(*value)) else {
                    self.fail(
                        function,
                        Some(block.0),
                        format!("ret operand v{} is undefined", value.0),
                    );
                    return;
                };
                if kind != return_kind {
                    self.fail(
                        function,
                        Some(block.0),
                        "ret operand type does not match the function return type".to_string(),
                    );
                }
            }
        }
    }

    fn check_store_shape(&mut self, function: u32, block: BlockId, instruction: &Instruction) {
        if instruction.flags.result_store && instruction.result.is_some() {
            self.fail(
                function,
                Some(block.0),
                "store must not define a result".to_string(),
            );
        }
    }

    // ------------------------------------------------------------------
    // Block pass.
    // ------------------------------------------------------------------

    /// Checks block integrity: single trailing terminator, targets in
    /// range, and the checked-site branch protocol.
    fn check_block(&mut self, function: u32, block: BlockId) {
        let blocks = &self.module.functions[function as usize].blocks;
        let block_data = &blocks[block.0 as usize];
        let mut saw_terminator = false;
        for (index, instruction) in block_data.instructions.iter().enumerate() {
            if saw_terminator {
                self.fail(
                    function,
                    Some(block.0),
                    "instructions after the block terminator".to_string(),
                );
                break;
            }
            if Instruction::is_terminator(instruction.opcode) {
                saw_terminator = true;
                match instruction.opcode {
                    Opcode::Branch => {
                        self.check_target(function, block, instruction.target);
                    }
                    Opcode::CondBranch => {
                        self.check_target(function, block, instruction.target);
                        self.check_target(function, block, instruction.false_target);
                    }
                    _ => {}
                }
            }
            if instruction.aux_defines_checked() {
                self.check_checked_site(
                    function,
                    block,
                    &block_data.instructions[(index + 1)..],
                    instruction,
                );
            }
        }
        if !saw_terminator {
            self.fail(
                function,
                Some(block.0),
                "block does not end with a terminator".to_string(),
            );
        }
    }

    /// Checks that a checked site is followed by `cond_branch` on its
    /// aux flag, per the frontend's panic protocol.
    fn check_checked_site(
        &mut self,
        function: u32,
        block: BlockId,
        rest: &[Instruction],
        instruction: &Instruction,
    ) {
        let ok = matches!(
            rest.first(),
            Some(next) if next.opcode == Opcode::CondBranch && next.lhs == instruction.aux
        );
        if !ok {
            self.fail(
                function,
                Some(block.0),
                "checked site must be followed by cond_branch on its aux flag".to_string(),
            );
        }
    }

    fn check_target(&mut self, function: u32, block: BlockId, target: Option<BlockId>) {
        let Some(target) = target else {
            self.fail(function, Some(block.0), "missing branch target".to_string());
            return;
        };
        // Block counts come from the parser's u32 section counts, so the
        // conversion cannot truncate for parsed modules.
        #[allow(clippy::cast_possible_truncation)]
        let count = self.module.functions[function as usize].blocks.len() as u32;
        if target.0 >= count {
            self.fail(
                function,
                Some(block.0),
                format!("branch target b{} out of range", target.0),
            );
        }
    }

    // ------------------------------------------------------------------
    // Join-cell pass.
    // ------------------------------------------------------------------

    /// Checks the join-cell protocol for every result cell.
    fn check_join_cells(&mut self, function: u32) {
        let function_data = &self.module.functions[function as usize];
        let mut cells: Vec<ValueId> = Vec::new();
        for block in &function_data.blocks {
            for instruction in &block.instructions {
                if instruction.flags.result_cell {
                    if block.id.0 != 0 {
                        self.fail(
                            function,
                            Some(block.id.0),
                            "result cell must be hoisted to the entry block".to_string(),
                        );
                    }
                    if let Some(cell) = instruction.result {
                        cells.push(cell);
                    }
                }
            }
        }
        for cell in cells {
            self.check_one_join_cell(function, cell);
        }
    }

    /// Checks one cell's protocol: every result store lives in a block
    /// with an edge into the merge block, and every edge into the merge
    /// block carries exactly one result store. Block indices derive
    /// from the parser's u32 block counts, so the conversions below
    /// cannot truncate for parsed modules.
    #[allow(clippy::cast_possible_truncation)]
    fn check_one_join_cell(&mut self, function: u32, cell: ValueId) {
        let function_data = &self.module.functions[function as usize];
        let mut store_blocks: Vec<u32> = Vec::new();
        let mut merge_block: Option<u32> = None;
        for block in &function_data.blocks {
            for instruction in &block.instructions {
                if instruction.opcode == Opcode::Store
                    && instruction.flags.result_store
                    && instruction.lhs == Some(cell)
                {
                    if instruction.const_bits != 0 {
                        self.fail(
                            function,
                            Some(block.id.0),
                            "join-cell store must use offset 0".to_string(),
                        );
                    }
                    // The protocol allows exactly one result store per
                    // block; a second would both fail the merge and
                    // slip past the per-edge count below.
                    if store_blocks.contains(&block.id.0) {
                        self.fail(
                            function,
                            Some(block.id.0),
                            "join-cell block carries more than one result store".to_string(),
                        );
                    }
                    store_blocks.push(block.id.0);
                }
            }
            if merge_block.is_none()
                && matches!(
                    block.instructions.first(),
                    Some(first) if first.opcode == Opcode::Load
                        && first.lhs == Some(cell)
                        && first.const_bits == 0
                )
            {
                merge_block = Some(block.id.0);
            }
        }
        let Some(merge) = merge_block else {
            self.fail(
                function,
                None,
                format!(
                    "join cell v{} has no merge block opening with its load",
                    cell.0
                ),
            );
            return;
        };
        for store_block in &store_blocks {
            let block = &function_data.blocks[*store_block as usize];
            let Some(last) = block.instructions.last() else {
                self.fail(
                    function,
                    Some(*store_block),
                    "join-cell store block has no terminator".to_string(),
                );
                continue;
            };
            let enters_merge = match last.opcode {
                Opcode::Branch => last.target == Some(BlockId(merge)),
                Opcode::CondBranch => {
                    last.target == Some(BlockId(merge)) || last.false_target == Some(BlockId(merge))
                }
                _ => false,
            };
            if !enters_merge {
                self.fail(
                    function,
                    Some(*store_block),
                    format!("join-cell store block must branch into the merge block b{merge}"),
                );
            }
        }
        for (block_index, block) in function_data.blocks.iter().enumerate() {
            if block_enters(block, merge) && !store_blocks.contains(&(block_index as u32)) {
                self.fail(
                    function,
                    Some(block_index as u32),
                    format!(
                        "edge into merge block b{merge} lacks a join-cell store to v{}",
                        cell.0
                    ),
                );
            }
        }
    }

    // ------------------------------------------------------------------
    // Dominance pass.
    // ------------------------------------------------------------------

    /// Computes dominators over reachable blocks and checks that every
    /// use is preceded by its definition.
    fn check_dominance(&mut self, function: u32) {
        let function_data = &self.module.functions[function as usize];
        let block_count = function_data.blocks.len();
        // Out-of-range targets are reported by the block pass; edge
        // extraction skips them so this pass cannot index out of bounds.
        let mut successors: Vec<Vec<u32>> = vec![Vec::new(); block_count];
        let mut predecessors: Vec<Vec<u32>> = vec![Vec::new(); block_count];
        // Block ids come from the parser's u32 block counts, so the
        // conversions cannot truncate for parsed modules.
        #[allow(clippy::cast_possible_truncation)]
        let mut add_edge = |from: usize, target: Option<BlockId>| {
            if let Some(target) = target
                && (target.0 as usize) < block_count
            {
                successors[from].push(target.0);
                predecessors[target.0 as usize].push(from as u32);
            }
        };
        for (index, block) in function_data.blocks.iter().enumerate() {
            let Some(last) = block.instructions.last() else {
                continue;
            };
            match last.opcode {
                Opcode::Branch => add_edge(index, last.target),
                Opcode::CondBranch => {
                    add_edge(index, last.target);
                    add_edge(index, last.false_target);
                }
                _ => {}
            }
        }

        let reachable = compute_reachable(&successors);
        let idom = compute_idoms(&successors, &predecessors, &reachable);
        self.check_uses(function, &idom, &reachable);
    }

    /// Checks def-before-use and block dominance for every operand use.
    /// Block and instruction indices derive from the parser's u32
    /// section counts, so the `as u32` conversions below cannot truncate
    /// for parsed modules.
    #[allow(clippy::cast_possible_truncation)]
    fn check_uses(&mut self, function: u32, idom: &[Option<u32>], reachable: &[bool]) {
        let function_data = &self.module.functions[function as usize];
        for (block_index, block) in function_data.blocks.iter().enumerate() {
            let block_reachable = reachable[block_index];
            for (index, instruction) in block.instructions.iter().enumerate() {
                for used in instruction_uses(instruction) {
                    let Some((_, def)) = self.module.value_def(used) else {
                        continue; // Undefined operands are reported by shape.
                    };
                    match def {
                        ValueDef::Param {
                            function: def_function,
                            ..
                        } => {
                            if def_function != function {
                                self.fail(
                                    function,
                                    Some(block_index as u32),
                                    format!("operand v{} is defined in another function", used.0),
                                );
                            }
                        }
                        ValueDef::Instr {
                            function: def_function,
                            block: def_block,
                            index: def_index,
                        }
                        | ValueDef::Aux {
                            function: def_function,
                            block: def_block,
                            index: def_index,
                        } => {
                            if def_function != function {
                                self.fail(
                                    function,
                                    Some(block_index as u32),
                                    format!("operand v{} is defined in another function", used.0),
                                );
                                continue;
                            }
                            if def_block.0 == block_index as u32 {
                                if def_index >= index as u32 {
                                    self.fail(
                                        function,
                                        Some(block_index as u32),
                                        format!(
                                            "use of v{} at {} precedes its definition",
                                            used.0, index
                                        ),
                                    );
                                }
                            } else if block_reachable
                                && !strictly_dominates(def_block.0, block_index as u32, idom)
                            {
                                self.fail(
                                    function,
                                    Some(block_index as u32),
                                    format!(
                                        "definition block of v{} does not dominate this use",
                                        used.0
                                    ),
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Whether the block's terminator has an edge into `merge`.
fn block_enters(block: &crate::model::Block, merge: u32) -> bool {
    let Some(last) = block.instructions.last() else {
        return false;
    };
    match last.opcode {
        Opcode::Branch => last.target == Some(BlockId(merge)),
        Opcode::CondBranch => {
            last.target == Some(BlockId(merge)) || last.false_target == Some(BlockId(merge))
        }
        _ => false,
    }
}

/// Marks the blocks reachable from the entry by flood fill.
fn compute_reachable(successors: &[Vec<u32>]) -> Vec<bool> {
    let mut reachable = vec![false; successors.len()];
    if successors.is_empty() {
        return reachable;
    }
    reachable[0] = true;
    let mut worklist = vec![0u32];
    while let Some(current) = worklist.pop() {
        for next in &successors[current as usize] {
            if !reachable[*next as usize] {
                reachable[*next as usize] = true;
                worklist.push(*next);
            }
        }
    }
    reachable
}

/// Computes immediate dominators over reachable blocks with the
/// iterative reverse-postorder algorithm of Cooper, Harvey, and Kennedy.
/// The entry block's immediate dominator is itself by convention.
fn compute_idoms(
    successors: &[Vec<u32>],
    predecessors: &[Vec<u32>],
    reachable: &[bool],
) -> Vec<Option<u32>> {
    let block_count = successors.len();
    let mut idom: Vec<Option<u32>> = vec![None; block_count];
    if block_count == 0 {
        return idom;
    }
    // Depth-first postorder over reachable blocks.
    let mut postorder: Vec<u32> = Vec::new();
    let mut visited = vec![false; block_count];
    visited[0] = true;
    let mut stack: Vec<(u32, usize)> = vec![(0, 0)];
    while let Some((node, edge_index)) = stack.last().copied() {
        let edges = &successors[node as usize];
        if edge_index < edges.len() {
            let next = edges[edge_index];
            stack.last_mut().expect("stack nonempty").1 += 1;
            if !visited[next as usize] {
                visited[next as usize] = true;
                stack.push((next, 0));
            }
        } else {
            postorder.push(node);
            stack.pop();
        }
    }
    let mut rpo: Vec<u32> = postorder;
    rpo.reverse();
    let mut rpo_index = vec![0usize; block_count];
    for (position, node) in rpo.iter().enumerate() {
        rpo_index[*node as usize] = position;
    }
    idom[0] = Some(0);
    let mut changed = true;
    while changed {
        changed = false;
        for node in &rpo {
            if *node == 0 {
                continue;
            }
            let mut picked: Option<u32> = None;
            for pred in &predecessors[*node as usize] {
                if !reachable[*pred as usize] || idom[*pred as usize].is_none() {
                    continue;
                }
                picked = match picked {
                    None => Some(*pred),
                    Some(current) => Some(intersect(current, *pred, &idom, &rpo_index)),
                };
            }
            if let Some(new_idom) = picked
                && idom[*node as usize] != Some(new_idom)
            {
                idom[*node as usize] = Some(new_idom);
                changed = true;
            }
        }
    }
    idom
}

/// Returns the closest common dominator of two blocks using the
/// reverse-postorder index tie-break of the Cooper-Harvey-Kennedy
/// algorithm. `idom` holds immediate dominators; `rpo_index` maps block
/// ids to their reverse-postorder position.
fn intersect(mut a: u32, mut b: u32, idom: &[Option<u32>], rpo_index: &[usize]) -> u32 {
    while a != b {
        while rpo_index[a as usize] > rpo_index[b as usize] {
            a = idom[a as usize].unwrap_or(0);
        }
        while rpo_index[b as usize] > rpo_index[a as usize] {
            b = idom[b as usize].unwrap_or(0);
        }
    }
    a
}

/// Strict dominance test: the def block strictly dominates the use
/// block when walking the idom chain from the use block reaches the def
/// block. The entry block's idom is itself by convention, so the walk
/// stops there instead of looping.
fn strictly_dominates(def_block: u32, use_block: u32, idom: &[Option<u32>]) -> bool {
    let mut current = use_block;
    while let Some(parent) = idom[current as usize] {
        if parent == current {
            // Entry block reached without passing the def block.
            return false;
        }
        if parent == def_block {
            return true;
        }
        current = parent;
    }
    false
}

/// The values an instruction uses as operands.
fn instruction_uses(instruction: &Instruction) -> Vec<ValueId> {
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
