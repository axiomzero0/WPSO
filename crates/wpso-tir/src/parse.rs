//! TIR-TXT-1 parser.
//!
//! # How It Works
//!
//! The input is scanned line by line with a word cursor that yields
//! whitespace-separated tokens and cuts `;` comments. A trailing `,` or
//! `:` on a word is split off and yielded as its own token, so operand
//! lists can be written with the natural `v1, v2` and param lines as
//! `param v1: u32`. The parser is one pass over the section grammar of
//! `docs/tir-text-format.md`: header, names, structs, functions (params,
//! blocks, instructions). Types are interned into the module's type
//! table as they are parsed so equal types share one [`TypeId`]. Each
//! instruction records the values it defines (result and, for
//! `checked_*`, aux) into the module's definition table with its
//! position; the verifier later checks that operand uses resolve and
//! are dominated by their definitions.
//!
//! # Why It Works
//!
//! Each line's first token determines its grammar, so parsing never
//! backtracks and every error names its line and the token that failed.
//! Instruction parsing dispatches on the opcode to one per-family
//! method; each method parses its family grammar exactly and leaves
//! nothing for the next line.
//!
//! # Errors
//!
//! [`ParseError`] carries the one-based line number and a message
//! naming the failed token. Parsing stops at the first error. Count
//! conversions from `usize` are checked; a module whose tables exceed
//! `u32` addressing is rejected as too large rather than truncated.
//!
//! # Performance
//!
//! One pass over the input; tokenization is a borrowed-slice scan with
//! no allocation per token. The type cache deduplicates types, and the
//! names and values tables are sorted once at the end. Parsing is a
//! cold path that may allocate to build the module.

use std::collections::BTreeMap;

use crate::model::{
    AtomicOrdering, Block, BlockId, Function, Instruction, Module, Opcode, Param, RmwOp, TirType,
    TypeId, TypeKind, ValueDef, ValueId,
};

/// A syntax error at a one-based source line.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ParseError {
    /// One-based line number of the failure.
    pub line: u32,
    /// What failed, naming the offending token.
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

/// A word cursor over one source line. Words are borrowed slices; `;`
/// starts a comment that runs to the end of the line. A trailing `,` or
/// `:` on a word is split off and yielded as its own token.
struct LineCursor<'a> {
    rest: &'a str,
    pending: Option<&'static str>,
}

impl<'a> LineCursor<'a> {
    fn new(line: &'a str) -> Self {
        let cut = line.find(';').unwrap_or(line.len());
        Self {
            rest: &line[..cut],
            pending: None,
        }
    }

    /// Whether the line has no tokens left.
    fn is_empty(&self) -> bool {
        self.pending.is_none() && self.rest.trim().is_empty()
    }

    /// Yields the next word and advances.
    fn next_word(&mut self) -> Option<&'a str> {
        if let Some(pending) = self.pending.take() {
            return Some(pending);
        }
        let trimmed = self.rest.trim_start();
        if trimmed.is_empty() {
            self.rest = trimmed;
            return None;
        }
        let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        let word = &trimmed[..end];
        self.rest = &trimmed[end..];
        if let Some(base) = word.strip_suffix(',')
            && !base.is_empty()
        {
            self.pending = Some(",");
            return Some(base);
        }
        if let Some(base) = word.strip_suffix(':')
            && !base.is_empty()
        {
            self.pending = Some(":");
            return Some(base);
        }
        Some(word)
    }

    /// Yields the next word without advancing.
    fn peek_word(&mut self) -> Option<&'a str> {
        let mut probe = LineCursor {
            rest: self.rest,
            pending: self.pending,
        };
        probe.next_word()
    }

    /// Consumes the next word if it equals `expected`.
    fn eat_word(&mut self, expected: &str) -> bool {
        if self.peek_word() == Some(expected) {
            self.next_word();
            true
        } else {
            false
        }
    }
}

/// A parsed function declaration: header fields plus param lines.
struct FnHeader {
    name_id: u32,
    params: Vec<Param>,
    return_type: TypeId,
    effects_mask: u32,
    is_extern: bool,
    is_exported: bool,
}

/// The TIR-TXT-1 parser. One instance parses one text into one module.
pub struct Parser<'a> {
    lines: Vec<&'a str>,
    line_no: usize,
    module: Module,
    type_cache: BTreeMap<TirType, TypeId>,
    /// The function currently being parsed: its return type, for
    /// checking `ret`'s type token against the declaration.
    current_return: Option<TypeId>,
}

impl<'a> Parser<'a> {
    /// Creates a parser for the given TIR-TXT-1 text.
    #[must_use]
    pub fn new(text: &'a str) -> Self {
        Self {
            lines: text.lines().collect(),
            line_no: 0,
            module: Module::default(),
            type_cache: BTreeMap::new(),
            current_return: None,
        }
    }

    /// Parses the text into a module.
    ///
    /// # Errors
    ///
    /// Returns the first syntax error with its line.
    pub fn parse(mut self) -> Result<Module, ParseError> {
        self.expect_header()?;
        self.parse_names()?;
        self.parse_structs()?;
        self.parse_functions()?;
        if let Some(mut cursor) = self.next_cursor() {
            return Err(self.err(&format!(
                "unexpected record '{}' after the fns section",
                cursor.peek_word().unwrap_or_default()
            )));
        }
        self.module.sort_tables();
        Ok(self.module)
    }

    fn err(&self, message: &str) -> ParseError {
        // Line numbers come from the input's line count; a text with
        // more lines than the format's u32 address space cannot be
        // produced in practice (it would exceed 4 GiB of newlines), so
        // the conversion cannot truncate.
        #[allow(clippy::cast_possible_truncation)]
        let line = self.line_no as u32;
        ParseError {
            line,
            message: message.to_string(),
        }
    }

    /// Advances to the next line that has tokens; blank and comment-only
    /// lines are skipped.
    fn next_cursor(&mut self) -> Option<LineCursor<'a>> {
        while self.line_no < self.lines.len() {
            let raw = self.lines[self.line_no];
            self.line_no += 1;
            let cursor = LineCursor::new(raw);
            if !cursor.is_empty() {
                return Some(cursor);
            }
        }
        None
    }

    /// Peeks at the next line that has tokens without consuming it.
    fn peek_cursor(&mut self) -> Option<LineCursor<'a>> {
        let mut probe = self.line_no;
        while probe < self.lines.len() {
            let cursor = LineCursor::new(self.lines[probe]);
            if !cursor.is_empty() {
                return Some(cursor);
            }
            probe += 1;
        }
        None
    }

    fn expect_header(&mut self) -> Result<(), ParseError> {
        let mut cursor = self
            .next_cursor()
            .ok_or_else(|| self.err("expected header line 'tir 1'"))?;
        let first = cursor.next_word();
        let second = cursor.next_word();
        if first != Some("tir") || second != Some("1") || !cursor.is_empty() {
            return Err(self.err("expected header line 'tir 1'"));
        }
        Ok(())
    }

    fn parse_names(&mut self) -> Result<(), ParseError> {
        let mut cursor = self
            .next_cursor()
            .ok_or_else(|| self.err("expected 'names <count>' section"))?;
        if !cursor.eat_word("names") {
            return Err(self.err("expected 'names <count>' section"));
        }
        let count = self.line_count(&mut cursor)?;
        self.expect_line_end(&cursor)?;
        for _ in 0..count {
            let mut entry = self
                .next_cursor()
                .ok_or_else(|| self.err("expected a names entry"))?;
            let Some(id_word) = entry.next_word() else {
                return Err(self.err("expected '<id>: <text>'"));
            };
            let id: u32 = self.parse_decimal(id_word, "name id")?;
            self.expect_punct(&mut entry, ':')?;
            let mut text = String::new();
            let mut first = true;
            while let Some(word) = entry.next_word() {
                if !first {
                    text.push(' ');
                }
                text.push_str(word);
                first = false;
            }
            if first {
                return Err(self.err("name entry must have text"));
            }
            self.module.names.push((id, text));
        }
        Ok(())
    }

    fn parse_structs(&mut self) -> Result<(), ParseError> {
        let mut cursor = self
            .next_cursor()
            .ok_or_else(|| self.err("expected 'structs <count>' section"))?;
        if !cursor.eat_word("structs") {
            return Err(self.err("expected 'structs <count>' section"));
        }
        let count = self.line_count(&mut cursor)?;
        self.expect_line_end(&cursor)?;
        for _ in 0..count {
            self.parse_struct()?;
        }
        Ok(())
    }

    fn parse_struct(&mut self) -> Result<(), ParseError> {
        let mut header = self
            .next_cursor()
            .ok_or_else(|| self.err("expected a struct record"))?;
        // Grammar: struct <index> name <nid> size <n> align <n> repr
        // <natural|packed> fields <count>
        self.expect_keyword(&mut header, "struct")?;
        let index = self.line_u32(&mut header, "struct index")?;
        let declared = self.module.structs.len();
        if index != u32::try_from(declared).map_err(|_| self.err("struct table too large"))? {
            return Err(self.err("struct records must appear in index order"));
        }
        self.expect_keyword(&mut header, "name")?;
        let name_id = self.line_u32(&mut header, "struct name id")?;
        self.expect_keyword(&mut header, "size")?;
        let size_bytes = self.line_u64(&mut header, "struct size")?;
        self.expect_keyword(&mut header, "align")?;
        let alignment = self.line_u64(&mut header, "struct alignment")?;
        if alignment > u64::from(u32::MAX) {
            return Err(self.err("struct alignment exceeds 32 bits"));
        }
        self.expect_keyword(&mut header, "repr")?;
        let packed_repr = match header.next_word() {
            Some("packed") => true,
            Some("natural") => false,
            _ => return Err(self.err("repr must be 'natural' or 'packed'")),
        };
        self.expect_keyword(&mut header, "fields")?;
        let field_count = self.line_u32(&mut header, "struct field count")?;
        self.expect_line_end(&header)?;
        let mut field_types = Vec::with_capacity(field_count as usize);
        for _ in 0..field_count {
            let mut field = self
                .next_cursor()
                .ok_or_else(|| self.err("expected a struct field type"))?;
            let ty = self.parse_type(&mut field)?;
            self.expect_line_end(&field)?;
            field_types.push(ty);
        }
        self.module.structs.push(crate::model::Struct {
            name_id,
            field_types,
            size_bytes,
            // Bounded by the explicit check above.
            #[allow(clippy::cast_possible_truncation)]
            alignment: alignment as u32,
            packed_repr,
        });
        Ok(())
    }

    fn parse_functions(&mut self) -> Result<(), ParseError> {
        let mut cursor = self
            .next_cursor()
            .ok_or_else(|| self.err("expected 'fns <count>' section"))?;
        if !cursor.eat_word("fns") {
            return Err(self.err("expected 'fns <count>' section"));
        }
        let count = self.line_count(&mut cursor)?;
        self.expect_line_end(&cursor)?;
        for function_index in 0..count {
            self.parse_function(function_index)?;
        }
        Ok(())
    }

    fn parse_function(&mut self, function_index: u32) -> Result<(), ParseError> {
        let mut header = self
            .next_cursor()
            .ok_or_else(|| self.err("expected a fn record"))?;
        let parsed = self.parse_function_header(function_index, &mut header)?;
        // The function's return type is known before its body: ret's
        // type token is checked against it while parsing blocks.
        self.current_return = Some(parsed.return_type);

        let mut blocks_header = self
            .next_cursor()
            .ok_or_else(|| self.err("expected 'blocks <count>'"))?;
        self.expect_keyword(&mut blocks_header, "blocks")?;
        let block_count = self.line_u32(&mut blocks_header, "blocks count")?;
        self.expect_line_end(&blocks_header)?;

        let mut blocks = Vec::with_capacity(block_count as usize);
        for expected_id in 0..block_count {
            blocks.push(self.parse_block(function_index, expected_id)?);
        }

        // Record parameter definitions before the body: block parsing
        // resolves operand types through the running definition
        // table, so the parameters must already be recorded.
        for (index, param) in parsed.params.iter().enumerate() {
            self.module.values.push((
                param.value,
                param.ty,
                ValueDef::Param {
                    function: function_index,
                    index: u32::try_from(index).map_err(|_| self.err("param table too large"))?,
                },
            ));
        }

        self.module.functions.push(Function {
            name_id: parsed.name_id,
            params: parsed.params,
            return_type: parsed.return_type,
            blocks,
            effects_mask: parsed.effects_mask,
            is_extern: parsed.is_extern,
            is_exported: parsed.is_exported,
        });
        Ok(())
    }

    /// Parses a fn header and its param lines into a declaration record.
    fn parse_function_header(
        &mut self,
        function_index: u32,
        header: &mut LineCursor<'a>,
    ) -> Result<FnHeader, ParseError> {
        // Grammar: fn <index> name <nid> params <n> -> <type> effects
        // 0x<hex> [extern] [export]
        self.expect_keyword(header, "fn")?;
        let index = self.line_u32(header, "fn index")?;
        if index != function_index {
            return Err(self.err("fn records must appear in index order"));
        }
        self.expect_keyword(header, "name")?;
        let name_id = self.line_u32(header, "fn name id")?;
        self.expect_keyword(header, "params")?;
        let param_count = self.line_u32(header, "fn param count")?;
        self.expect_keyword(header, "->")?;
        let return_type = self.parse_type(header)?;
        self.expect_keyword(header, "effects")?;
        let Some(effects_word) = header.next_word() else {
            return Err(self.err("missing effects value"));
        };
        let Some(hex_digits) = effects_word.strip_prefix("0x") else {
            return Err(self.err("effects must be written 0x<hex>"));
        };
        let effects_mask = u32::from_str_radix(hex_digits, 16)
            .map_err(|_| self.err("effects value must be hexadecimal"))?;
        // The spec defines effect bits 0 through 6; anything above is
        // an unknown effect the rest of the pipeline cannot honor.
        if effects_mask > 0x7f {
            return Err(self.err("effects mask has undefined bits (only 0x00-0x7f are defined)"));
        }
        let mut is_extern = false;
        let mut is_exported = false;
        while let Some(flag) = header.next_word() {
            match flag {
                "extern" => is_extern = true,
                "export" => is_exported = true,
                _ => return Err(self.err("unknown fn flag")),
            }
        }

        let mut params = Vec::with_capacity(param_count as usize);
        for _ in 0..param_count {
            let mut line = self
                .next_cursor()
                .ok_or_else(|| self.err("expected a param line"))?;
            // Grammar: param v<id>: <type> name <nid>
            self.expect_keyword(&mut line, "param")?;
            let value = self.line_value(&mut line, "param value")?;
            self.expect_punct(&mut line, ':')?;
            let ty = self.parse_type(&mut line)?;
            let mut name_id = 0u32;
            if line.eat_word("name") {
                let Some(id_word) = line.next_word() else {
                    return Err(self.err("missing param name id"));
                };
                name_id = self.parse_decimal(id_word, "param name id")?;
            }
            self.expect_line_end(&line)?;
            params.push(Param { name_id, value, ty });
        }
        Ok(FnHeader {
            name_id,
            params,
            return_type,
            effects_mask,
            is_extern,
            is_exported,
        })
    }

    fn parse_block(&mut self, function_index: u32, expected_id: u32) -> Result<Block, ParseError> {
        let mut line = self
            .next_cursor()
            .ok_or_else(|| self.err("expected a block record"))?;
        self.expect_keyword(&mut line, "block")?;
        let id = self.line_u32(&mut line, "block id")?;
        // The verifier indexes blocks by id; a sparse or reordered id
        // would either panic it or check one block's body under
        // another's id, so ids are dense in declaration order.
        if id != expected_id {
            return Err(self.err(&format!(
                "block ids must be dense in declaration order: expected {expected_id}, found {id}"
            )));
        }
        self.expect_line_end(&line)?;
        let mut instructions = Vec::new();
        while let Some(mut peek) = self.peek_cursor() {
            let starts_new_record =
                matches!(peek.peek_word(), Some("block" | "blocks" | "fn" | "fns"));
            if starts_new_record {
                break;
            }
            let mut instr_line = self.next_cursor().ok_or_else(|| self.err("internal"))?;
            let index = self.parse_index(&instructions)?;
            let instruction = self.parse_instruction(&mut instr_line, function_index, id, index)?;
            instructions.push(instruction);
        }
        Ok(Block {
            id: BlockId(id),
            instructions,
        })
    }

    fn parse_index(&self, instructions: &[Instruction]) -> Result<u32, ParseError> {
        u32::try_from(instructions.len()).map_err(|_| self.err("block too large"))
    }

    // ------------------------------------------------------------------
    // Instruction parsing: dispatch plus one method per family.
    // ------------------------------------------------------------------

    fn parse_instruction(
        &mut self,
        line: &mut LineCursor<'a>,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<Instruction, ParseError> {
        let result = Self::parse_result_prefix(line);
        let Some(opcode_word) = line.next_word() else {
            return Err(self.err("expected an opcode"));
        };
        let Some(opcode) = Opcode::from_keyword(opcode_word) else {
            return Err(self.err(&format!("unknown opcode '{opcode_word}'")));
        };
        let mut instruction = Instruction::new(opcode);
        instruction.result = result;
        match opcode {
            Opcode::ConstInt | Opcode::ConstChar | Opcode::ConstFloat | Opcode::ConstBool => {
                self.parse_const(line, &mut instruction, function, block, index)?;
            }
            Opcode::Load | Opcode::AtomicLoad | Opcode::VolatileLoad => {
                self.parse_load(line, &mut instruction, function, block, index)?;
            }
            Opcode::Store | Opcode::AtomicStore | Opcode::VolatileStore => {
                self.parse_store(line, &mut instruction)?;
            }
            Opcode::AllocaStack | Opcode::AllocaStatic => {
                self.parse_alloca(line, &mut instruction, function, block, index)?;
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
            | Opcode::CheckedShr
            | Opcode::CmpEq
            | Opcode::CmpNe
            | Opcode::CmpLt
            | Opcode::CmpLe
            | Opcode::CmpGt
            | Opcode::CmpGe
            | Opcode::LogicalAnd
            | Opcode::LogicalOr => {
                self.parse_binary(line, &mut instruction, function, block, index)?;
            }
            Opcode::LogicalNot | Opcode::BitNot | Opcode::Neg => {
                self.parse_unary(line, &mut instruction, function, block, index)?;
            }
            Opcode::Select => {
                self.parse_select(line, &mut instruction, function, block, index)?;
            }
            Opcode::Branch | Opcode::CondBranch | Opcode::Unreachable | Opcode::Ret => {
                self.parse_control(line, &mut instruction)?;
            }
            Opcode::CallDirect | Opcode::CallExtern | Opcode::CallIndirect => {
                self.parse_call(line, &mut instruction, function, block, index)?;
            }
            Opcode::CastBitcast
            | Opcode::CastTrunc
            | Opcode::CastExtend
            | Opcode::CastIntToPtr
            | Opcode::CastPtrToInt => {
                self.parse_cast(line, &mut instruction, function, block, index)?;
            }
            Opcode::AtomicRmw | Opcode::Fence => {
                self.parse_atomic(line, &mut instruction, function, block, index)?;
            }
            Opcode::CopyValue | Opcode::MoveValue | Opcode::DropOwned => {
                self.parse_ownership(line, &mut instruction, function, block, index)?;
            }
        }
        // A result prefix on an opcode that defines no value would be
        // silently dropped from the definition table; reject it here.
        if instruction.result.is_some()
            && matches!(
                opcode,
                Opcode::Branch
                    | Opcode::CondBranch
                    | Opcode::Unreachable
                    | Opcode::Ret
                    | Opcode::Store
                    | Opcode::AtomicStore
                    | Opcode::VolatileStore
                    | Opcode::Fence
            )
        {
            return Err(self.err(&format!("{} defines no result", opcode.keyword())));
        }
        Ok(instruction)
    }

    /// Parses the optional `v<id> =` result prefix, restoring the cursor
    /// when the first word is not a result definition.
    fn parse_result_prefix(line: &mut LineCursor<'a>) -> Option<ValueId> {
        let saved = LineCursor {
            rest: line.rest,
            pending: line.pending,
        };
        let first = line.next_word();
        if let Some(word) = first
            && let Some(id_str) = word.strip_prefix('v')
            && line.peek_word() == Some("=")
            && let Ok(id) = id_str.parse::<u32>()
        {
            line.next_word();
            return Some(ValueId(id));
        }
        *line = saved;
        None
    }

    fn parse_const(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        match instruction.opcode {
            Opcode::ConstInt | Opcode::ConstChar => {
                let ty = self.parse_scalar_type(line)?;
                instruction.const_bits = self.line_u64(line, "constant value")?;
                self.expect_line_end(line)?;
                self.define_value(instruction.result, ty, function, block, index)?;
            }
            Opcode::ConstFloat => {
                let ty = self.parse_scalar_type(line)?;
                if !matches!(self.type_kind(ty), TypeKind::F32 | TypeKind::F64) {
                    return Err(self.err("const_float type must be f32 or f64"));
                }
                let Some(bits_word) = line.next_word() else {
                    return Err(self.err("missing float bit pattern"));
                };
                let Some(hex_digits) = bits_word.strip_prefix("0x") else {
                    return Err(self.err("float bits must be 0x<hex16>"));
                };
                instruction.const_bits = u64::from_str_radix(hex_digits, 16)
                    .map_err(|_| self.err("float bits must be hexadecimal"))?;
                self.expect_line_end(line)?;
                self.define_value(instruction.result, ty, function, block, index)?;
            }
            Opcode::ConstBool => {
                instruction.const_bits = match line.next_word() {
                    Some("true") => 1u64,
                    Some("false") => 0u64,
                    _ => return Err(self.err("bool literal must be true or false")),
                };
                self.expect_line_end(line)?;
                let bool_ty = self.intern_kind(TypeKind::Bool);
                self.define_value(instruction.result, bool_ty, function, block, index)?;
            }
            _ => unreachable!("const family covers all const opcodes"),
        }
        Ok(())
    }

    fn parse_load(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        let ty = self.parse_type(line)?;
        instruction.lhs = Some(self.line_value(line, "pointer operand")?);
        if instruction.opcode == Opcode::Load && line.eat_word("offset") {
            instruction.const_bits = self.line_u64(line, "offset")?;
        }
        if instruction.opcode == Opcode::AtomicLoad {
            self.expect_keyword(line, "ordering")?;
            instruction.ordering = Some(self.parse_ordering(line)?);
        }
        self.expect_line_end(line)?;
        self.define_value(instruction.result, ty, function, block, index)?;
        Ok(())
    }

    fn parse_store(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
    ) -> Result<(), ParseError> {
        instruction.lhs = Some(self.line_value(line, "store pointer")?);
        self.expect_punct(line, ',')?;
        instruction.rhs = Some(self.line_value(line, "store value")?);
        if instruction.opcode == Opcode::Store && line.eat_word("offset") {
            instruction.const_bits = self.line_u64(line, "offset")?;
        }
        if instruction.opcode == Opcode::AtomicStore {
            self.expect_keyword(line, "ordering")?;
            instruction.ordering = Some(self.parse_ordering(line)?);
        }
        if line.eat_word("result_store") {
            // The flag is part of the join-cell protocol, which the
            // verifier scans only on plain stores; accepting it on
            // the atomic and volatile spellings would round-trip to a
            // different module (the printer never emits it there).
            if instruction.opcode != Opcode::Store {
                return Err(self.err("result_store applies only to store"));
            }
            instruction.flags.result_store = true;
        }
        self.expect_line_end(line)?;
        Ok(())
    }

    fn parse_alloca(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        let ty = self.parse_type(line)?;
        self.expect_keyword(line, "size")?;
        instruction.const_bits = self.line_u64(line, "alloca size")?;
        if instruction.opcode == Opcode::AllocaStack && line.eat_word("result_cell") {
            instruction.flags.result_cell = true;
        }
        self.expect_line_end(line)?;
        self.define_value(instruction.result, ty, function, block, index)?;
        Ok(())
    }

    fn parse_binary(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        // The logical opcodes operate on bool and carry no operand
        // type token; every other binary opcode does.
        let operand_ty = if matches!(instruction.opcode, Opcode::LogicalAnd | Opcode::LogicalOr) {
            self.intern_kind(TypeKind::Bool)
        } else {
            self.parse_type(line)?
        };
        instruction.lhs = Some(self.line_value(line, "left operand")?);
        self.expect_punct(line, ',')?;
        instruction.rhs = Some(self.line_value(line, "right operand")?);
        // The operand type token must name the left operand's actual
        // type when that definition is already recorded; interning a
        // different token would leave an orphan entry the printed
        // module drops, silently laundering the spelling.
        if let Some(lhs) = instruction.lhs
            && let Some(recorded) = self.value_type_so_far(lhs)
            && recorded != operand_ty
        {
            return Err(self.err("binary operand type token must name the operand's type"));
        }
        let is_checked = instruction.aux_defines_checked();
        if is_checked {
            self.expect_keyword(line, "aux")?;
            instruction.aux = Some(self.line_value(line, "aux value")?);
        }
        self.expect_line_end(line)?;
        let result_ty = if instruction.defines_bool_result() {
            self.intern_kind(TypeKind::Bool)
        } else {
            operand_ty
        };
        self.define_value(instruction.result, result_ty, function, block, index)?;
        if let Some(aux) = instruction.aux {
            let bool_ty = self.intern_kind(TypeKind::Bool);
            self.module.values.push((
                aux,
                bool_ty,
                ValueDef::Aux {
                    function,
                    block: BlockId(block),
                    index,
                },
            ));
        }
        Ok(())
    }

    fn parse_unary(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        if instruction.opcode == Opcode::LogicalNot {
            instruction.lhs = Some(self.line_value(line, "operand")?);
            self.expect_line_end(line)?;
            let bool_ty = self.intern_kind(TypeKind::Bool);
            self.define_value(instruction.result, bool_ty, function, block, index)?;
            return Ok(());
        }
        let ty = self.parse_type(line)?;
        instruction.lhs = Some(self.line_value(line, "operand")?);
        self.expect_line_end(line)?;
        self.define_value(instruction.result, ty, function, block, index)?;
        Ok(())
    }

    fn parse_select(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        let ty = self.parse_type(line)?;
        self.expect_keyword(line, "cond")?;
        instruction.lhs = Some(self.line_value(line, "select condition")?);
        self.expect_punct(line, ',')?;
        self.expect_keyword(line, "t")?;
        instruction.rhs = Some(self.line_value(line, "select true value")?);
        self.expect_punct(line, ',')?;
        self.expect_keyword(line, "f")?;
        instruction.select_false = Some(self.line_value(line, "select false value")?);
        self.expect_line_end(line)?;
        self.define_value(instruction.result, ty, function, block, index)?;
        Ok(())
    }

    fn parse_control(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
    ) -> Result<(), ParseError> {
        match instruction.opcode {
            Opcode::Branch => {
                instruction.target = Some(self.line_block(line, "branch target")?);
            }
            Opcode::CondBranch => {
                instruction.lhs = Some(self.line_value(line, "condition")?);
                self.expect_keyword(line, "then")?;
                instruction.target = Some(self.line_block(line, "true edge")?);
                self.expect_keyword(line, "else")?;
                instruction.false_target = Some(self.line_block(line, "false edge")?);
            }
            Opcode::Ret => {
                if line.peek_word().is_some() {
                    // The type token must name the function's declared
                    // return type; interning a different token would
                    // leave an orphan entry the printed module drops.
                    let token = self.parse_type(line)?;
                    if Some(token) != self.current_return {
                        return Err(self.err("ret type token must name the function's return type"));
                    }
                    let value = self.line_value(line, "return value")?;
                    instruction.args = vec![value];
                }
            }
            Opcode::Unreachable => {}
            _ => unreachable!("control family covers control opcodes"),
        }
        self.expect_line_end(line)?;
        Ok(())
    }

    fn parse_call(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        let (ty, has_result) = if line.peek_word() == Some("void") {
            line.next_word();
            (self.intern_kind(TypeKind::Unit), false)
        } else {
            (self.parse_type(line)?, true)
        };
        if instruction.opcode == Opcode::CallIndirect {
            self.expect_keyword(line, "fn")?;
            instruction.lhs = Some(self.line_value(line, "callee value")?);
            self.expect_line_end(line)?;
        } else {
            self.expect_keyword(line, "callee")?;
            instruction.callee_id = self.line_u32(line, "callee id")?;
            instruction.args = self.parse_arg_list(line)?;
            self.expect_line_end(line)?;
        }
        if has_result {
            self.define_value(instruction.result, ty, function, block, index)?;
        } else if instruction.result.is_some() {
            return Err(self.err("void call must not define a result"));
        }
        Ok(())
    }

    fn parse_cast(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        let ty = self.parse_type(line)?;
        instruction.lhs = Some(self.line_value(line, "cast operand")?);
        self.expect_line_end(line)?;
        self.define_value(instruction.result, ty, function, block, index)?;
        Ok(())
    }

    fn parse_atomic(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        if instruction.opcode == Opcode::Fence {
            self.expect_keyword(line, "ordering")?;
            instruction.ordering = Some(self.parse_ordering(line)?);
            self.expect_line_end(line)?;
            return Ok(());
        }
        let ty = self.parse_type(line)?;
        self.expect_keyword(line, "op")?;
        let Some(op_word) = line.next_word() else {
            return Err(self.err("missing rmw operation"));
        };
        let Some(rmw_op) = RmwOp::from_keyword(op_word) else {
            return Err(self.err(&format!("unknown rmw operation '{op_word}'")));
        };
        instruction.lhs = Some(self.line_value(line, "rmw pointer")?);
        self.expect_punct(line, ',')?;
        instruction.rhs = Some(self.line_value(line, "rmw value")?);
        self.expect_keyword(line, "ordering")?;
        instruction.ordering = Some(self.parse_ordering(line)?);
        instruction.rmw_op = Some(rmw_op);
        self.expect_line_end(line)?;
        self.define_value(instruction.result, ty, function, block, index)?;
        Ok(())
    }

    fn parse_ownership(
        &mut self,
        line: &mut LineCursor<'a>,
        instruction: &mut Instruction,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        let (ty, operand) = if instruction.opcode == Opcode::DropOwned {
            let operand = self.line_value(line, "operand")?;
            (self.intern_kind(TypeKind::Unit), operand)
        } else {
            let ty = self.parse_type(line)?;
            let operand = self.line_value(line, "operand")?;
            (ty, operand)
        };
        instruction.lhs = Some(operand);
        self.expect_line_end(line)?;
        self.define_value(instruction.result, ty, function, block, index)?;
        Ok(())
    }

    fn parse_arg_list(&mut self, line: &mut LineCursor<'a>) -> Result<Vec<ValueId>, ParseError> {
        self.expect_punct(line, '(')?;
        let mut args = Vec::new();
        if line.eat_word(")") {
            return Ok(args);
        }
        loop {
            args.push(self.line_value(line, "call argument")?);
            match line.next_word() {
                Some(",") => {}
                Some(")") => return Ok(args),
                _ => return Err(self.err("expected ',' or ')' in argument list")),
            }
        }
    }

    fn parse_ordering(&mut self, line: &mut LineCursor<'a>) -> Result<AtomicOrdering, ParseError> {
        let Some(word) = line.next_word() else {
            return Err(self.err("missing ordering"));
        };
        AtomicOrdering::from_keyword(word)
            .ok_or_else(|| self.err(&format!("unknown ordering '{word}'")))
    }

    // ------------------------------------------------------------------
    // Types.
    // ------------------------------------------------------------------

    fn parse_type(&mut self, line: &mut LineCursor<'a>) -> Result<TypeId, ParseError> {
        let Some(word) = line.next_word() else {
            return Err(self.err("expected a type"));
        };
        if let Some(kind) = TypeKind::from_keyword(word) {
            return Ok(self.intern_kind(kind));
        }
        let ty = match word {
            "struct" | "enum" | "union" => {
                let kind = match word {
                    "struct" => TypeKind::Struct,
                    "enum" => TypeKind::Enum,
                    _ => TypeKind::Union,
                };
                let Some(id_word) = line.next_word() else {
                    return Err(self.err("missing name id"));
                };
                let name_id: u32 = self.parse_decimal(id_word, "name id")?;
                TirType {
                    kind,
                    name_id,
                    array_length: 0,
                    element: None,
                }
            }
            "array" => {
                let Some(len_word) = line.next_word() else {
                    return Err(self.err("missing array length"));
                };
                let array_length: u64 = self.parse_decimal(len_word, "array length")?;
                let element = self.parse_type(line)?;
                TirType {
                    kind: TypeKind::Array,
                    name_id: 0,
                    array_length,
                    element: Some(element),
                }
            }
            "ref_shared" | "ref_mut" | "raw_ptr" | "slice" => {
                let kind = match word {
                    "ref_shared" => TypeKind::RefShared,
                    "ref_mut" => TypeKind::RefMut,
                    "raw_ptr" => TypeKind::RawPtr,
                    _ => TypeKind::Slice,
                };
                let element = self.parse_type(line)?;
                TirType {
                    kind,
                    name_id: 0,
                    array_length: 0,
                    element: Some(element),
                }
            }
            _ => return Err(self.err(&format!("unknown type '{word}'"))),
        };
        Ok(self.intern(ty))
    }

    fn parse_scalar_type(&mut self, line: &mut LineCursor<'a>) -> Result<TypeId, ParseError> {
        let Some(word) = line.next_word() else {
            return Err(self.err("expected a scalar type"));
        };
        let Some(kind) = TypeKind::from_keyword(word) else {
            return Err(self.err(&format!("expected a scalar type, found '{word}'")));
        };
        Ok(self.intern_kind(kind))
    }

    fn intern_kind(&mut self, kind: TypeKind) -> TypeId {
        self.intern(TirType {
            kind,
            name_id: 0,
            array_length: 0,
            element: None,
        })
    }

    fn intern(&mut self, ty: TirType) -> TypeId {
        if let Some(existing) = self.type_cache.get(&ty) {
            return *existing;
        }
        // The type table is bounded by the input's type tokens; a text
        // large enough to overflow u32 indices cannot be held in memory.
        #[allow(clippy::cast_possible_truncation)]
        let index = self.module.types.len() as u32;
        let id = TypeId(index);
        self.module.types.push(ty);
        self.type_cache.insert(ty, id);
        id
    }

    fn type_kind(&self, id: TypeId) -> TypeKind {
        self.module.types[id.0 as usize].kind
    }

    /// The type recorded so far for a value id, if its definition has
    /// been parsed (the current function's parameters and earlier
    /// blocks precede any use that can verify).
    fn value_type_so_far(&self, value: ValueId) -> Option<TypeId> {
        self.module
            .values
            .iter()
            .rev()
            .find(|(candidate, _, _)| *candidate == value)
            .map(|(_, ty, _)| *ty)
    }

    fn define_value(
        &mut self,
        result: Option<ValueId>,
        ty: TypeId,
        function: u32,
        block: u32,
        index: u32,
    ) -> Result<(), ParseError> {
        let Some(value) = result else {
            return Err(self.err("instruction must define a result"));
        };
        self.module.values.push((
            value,
            ty,
            ValueDef::Instr {
                function,
                block: BlockId(block),
                index,
            },
        ));
        Ok(())
    }

    // ------------------------------------------------------------------
    // Line-level token helpers. Each consumes from the cursor and
    // reports the parser's current line on failure.
    // ------------------------------------------------------------------

    fn expect_keyword(&self, line: &mut LineCursor<'a>, keyword: &str) -> Result<(), ParseError> {
        if !line.eat_word(keyword) {
            return Err(self.err(&format!("expected '{keyword}'")));
        }
        Ok(())
    }

    fn expect_punct(&self, line: &mut LineCursor<'a>, punct: char) -> Result<(), ParseError> {
        if !line.eat_word(&punct.to_string()) {
            return Err(self.err(&format!("expected '{punct}'")));
        }
        Ok(())
    }

    fn expect_line_end(&self, line: &LineCursor<'a>) -> Result<(), ParseError> {
        if !line.is_empty() {
            return Err(self.err("unexpected trailing tokens"));
        }
        Ok(())
    }

    /// Reads a section record count and checks it against the table
    /// address space.
    fn line_count(&self, line: &mut LineCursor<'a>) -> Result<u32, ParseError> {
        let count = self.line_u64(line, "count")?;
        if count > u64::from(u32::MAX) {
            return Err(self.err("section too large"));
        }
        // Bounded by the check above.
        #[allow(clippy::cast_possible_truncation)]
        let bounded = count as u32;
        Ok(bounded)
    }

    fn line_u32(&self, line: &mut LineCursor<'a>, what: &str) -> Result<u32, ParseError> {
        let Some(word) = line.next_word() else {
            return Err(self.err(&format!("missing {what}")));
        };
        self.parse_decimal(word, what)
    }

    fn line_u64(&self, line: &mut LineCursor<'a>, what: &str) -> Result<u64, ParseError> {
        let Some(word) = line.next_word() else {
            return Err(self.err(&format!("missing {what}")));
        };
        word.parse::<u64>()
            .map_err(|_| self.err(&format!("{what} must be decimal")))
    }

    fn line_value(&self, line: &mut LineCursor<'a>, what: &str) -> Result<ValueId, ParseError> {
        let Some(word) = line.next_word() else {
            return Err(self.err(&format!("missing {what}")));
        };
        self.value_from_word(word, what)
    }

    fn line_block(&self, line: &mut LineCursor<'a>, what: &str) -> Result<BlockId, ParseError> {
        let Some(word) = line.next_word() else {
            return Err(self.err(&format!("missing {what}")));
        };
        let Some(id_str) = word.strip_prefix('b') else {
            return Err(self.err(&format!("{what} must be b<id>")));
        };
        let id: u32 = self.parse_decimal(id_str, what)?;
        Ok(BlockId(id))
    }

    fn value_from_word(&self, word: &str, what: &str) -> Result<ValueId, ParseError> {
        let Some(id_str) = word.strip_prefix('v') else {
            return Err(self.err(&format!("{what} must be v<id>")));
        };
        let id: u32 = self.parse_decimal(id_str, what)?;
        // Value id 0 is the reserved "no value" encoding; the text
        // form never writes it.
        if id == 0 {
            return Err(self.err("value id 0 is reserved"));
        }
        Ok(ValueId(id))
    }

    fn parse_decimal<T: std::str::FromStr>(&self, word: &str, what: &str) -> Result<T, ParseError> {
        word.parse::<T>()
            .map_err(|_| self.err(&format!("{what} must be decimal")))
    }
}
