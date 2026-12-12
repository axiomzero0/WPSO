# TIR-TXT-1: textual Tether IR interchange format

## 1. Purpose

TIR-TXT-1 is the serialization of the Tether intermediate representation
(TIR) used as the interchange format between the Tether compiler
frontend and WPSO. The in-memory TIR structures are defined by
`tether-compiler/include/tether/ir/tir.hpp`; TIR-TXT-1 is a faithful,
line-oriented projection of those structures plus the name table needed
to interpret interner ids. The format supports every opcode of the TIR
contract so that any `TirModule` can round-trip through it.

## 2. File layout

A TIR-TXT-1 file is UTF-8 text. It contains four sections in fixed order.

```
tir 1
names <count>
<id>: <text>
...
structs <count>
struct <index> name <name_id> size <bytes> align <bytes> repr <natural|packed> fields <count>
  <type>
  ...
fns <count>
fn <index> name <name_id> params <count> -> <type> effects 0x<hex> [extern] [export]
param v<id>: <type> name <name_id>
blocks <count>
block <id>
  <instruction>
  ...
```

1. The header line `tir 1` declares the format identifier and version.
2. The `names` section maps interner ids to their text. Every name id
   referenced elsewhere in the file may resolve through this table or
   through the deterministic fallback `_n<id>`.
3. The `structs` section lists the module's `TirStruct` records in
   declaration order. `<index>` is the position in this list. Field
   types follow, one per line, indented by two spaces.
4. The `fns` section lists every `TirFunction` in declaration order.
   `<index>` is the position in this list and is the target of
   `call_direct` callee ids. Parameters follow the function line, one
   per line, before `blocks`.

Blank lines and lines starting with `;` are comments and are ignored
everywhere between records.

## 3. Types

A type is written as follows.

| Type | Spelling |
|---|---|
| `TypeKind::unit` | `unit` |
| `TypeKind::never` | `never` |
| `TypeKind::bool_` | `bool` |
| `TypeKind::char_` | `char` |
| `TypeKind::i8`..`i64` | `i8` `i16` `i32` `i64` |
| `TypeKind::isize` | `isize` |
| `TypeKind::u8`..`u64` | `u8` `u16` `u32` `u64` |
| `TypeKind::usize` | `usize` |
| `TypeKind::f32` `f64` | `f32` `f64` |
| `TypeKind::array` | `array <len> <type>` |
| `TypeKind::struct_` | `struct <name_id>` |
| `TypeKind::enum_` | `enum <name_id>` |
| `TypeKind::union_` | `union <name_id>` |
| `TypeKind::ref_shared` | `ref_shared <type>` |
| `TypeKind::ref_mut` | `ref_mut <type>` |
| `TypeKind::raw_ptr` | `raw_ptr <type>` |
| `TypeKind::slice` | `slice <type>` |
| `TypeKind::fn_ptr` | `fn_ptr` |
| `TypeKind::trait_object` | `trait_object` |

`array`, `ref_shared`, `ref_mut`, `raw_ptr`, and `slice` carry their
element type. The Tether 0.1 frontend produces element types only for
these composite kinds; a missing element is an error.

## 4. Values and blocks

A value reference is `v<id>` where `<id>` is the module-wide value id
assigned by the frontend's `next_value_id` counter starting at 1. Id 0
is the "no value" encoding and never appears in the text. Value ids are
unique per module across all functions.

A block reference is `b<id>` where `<id>` is the per-function block id
in creation order. Block 0 is the entry block. Block lists are printed
in list order, which is the creation order of the in-memory
`TirFunction.blocks` vector and is not required to be a CFG traversal
order.

Parameters are written as `param v<id>: <type> name <name_id>` and
appear directly after the `fn` line, one per line, before `blocks`.

## 5. Instructions

Each instruction occupies one line. `<result> =` prefixes an
instruction that defines a value. Operand spellings follow the field
protocol of `tir.hpp`; every opcode is listed. Optional spellings in
brackets apply only where the field is nonzero.

### 5.1 Constants

```
v3 = const_int <type> <decimal>
v4 = const_float <f32|f64> 0x<hex16>
v5 = const_bool <true|false>
v6 = const_char <decimal>
```

`const_int` and `const_char` carry the raw 64-bit pattern in
`const_bits`. `const_float` carries the IEEE-754 double bit pattern of
the value in `const_bits` for both `f32` and `f64` results; this
matches the frontend, which always stores the double representation.

### 5.2 Memory

```
v7 = load <type> v<ptr> offset <bytes>
store v<ptr>, v<value> offset <bytes> [result_store]
v8 = alloca <type> size <bytes> [result_cell]
v9 = alloca_static <type> size <bytes>
```

`load` and `store` carry the byte offset in `const_bits`. `alloca`
(`alloca_stack`) carries the cell's byte size in `const_bits`; its
result type is the cell's value type. `result_cell` sets
`k_flag_result_cell` and `result_store` sets `k_flag_result_store` on
the join-cell protocol described in section 6.2.

### 5.3 Arithmetic

```
v10 = add <type> v1, v2
v11 = checked_add <type> v1, v2 aux v12
v13 = wrapping_add <type> v1, v2
```

Opcodes: `add sub mul div rem` (floating point only),
`checked_add checked_sub checked_mul checked_div checked_rem
checked_shl checked_shr`, `wrapping_add wrapping_sub wrapping_mul
wrapping_shl wrapping_shr`, `bit_and bit_or bit_xor`, `shift_left
shift_right`. Only `checked_*` carry `aux`, which is always a `bool`
value defined by the same instruction.

### 5.4 Comparison, logical, select, unary

```
v14 = cmp_lt <type> v1, v2
v15 = logical_and v1, v2
v16 = logical_not v1
v17 = bit_not <type> v1
v18 = neg <type> v1
v19 = select <type> cond v<c>, t v<t>, f v<f>
```

Opcodes: `cmp_eq cmp_ne cmp_lt cmp_le cmp_gt cmp_ge`, `logical_and
logical_or logical_not`, `bit_not`, `neg`. Comparison signedness is
taken from the left operand's type by the backend; the printed type is
the comparison operand type. `logical_*` operate on `bool`. Unary
opcodes carry their operand in `lhs` (the frontend duplicates it into
`rhs`; the backend reads only `lhs`).

`select` carries the condition in `lhs`, the true value in `rhs`, and
the false value's id in `target_block`, per the backend contract.

### 5.5 Control flow

```
branch b<target>
cond_branch v<cond> then b<true> else b<false>
unreachable
ret
ret <type> v<value>
```

`branch` carries its target in `target_block`. `cond_branch` carries
the condition in `lhs`, the true edge in `target_block`, and the false
edge in `rhs.id` per the backend contract; the text form names both
edges explicitly. A block that ends in a terminator must not contain
further instructions.

### 5.6 Calls

```
v20 = call_direct <type> callee <index> ( v1, v2 )
call_direct void callee <index> ( )
v21 = call_indirect <type> fn v<f>
v22 = call_extern <type> callee <index> ( v1 )
call_extern void callee 0 ( v23 )
```

`call_direct` callee ids index `fns`. `call_extern` callee id 0 is the
reserved `tether_panic(i32)`; ids from 1 index the module's extern
declarations in order. `call_indirect` carries the function value in
`lhs` and takes no arguments.

### 5.7 Casts

```
v24 = cast_trunc <type> v1
```

Opcodes: `cast_bitcast cast_trunc cast_extend cast_inttoptr
cast_ptrtoint`. The printed type is the result type; the operand type
is the operand's own type.

### 5.8 Atomics and volatile

```
v25 = atomic_load <type> v<ptr> ordering <name>
atomic_store v<ptr>, v<value> ordering <name>
v26 = atomic_rmw <type> op <rmw-op> v<ptr>, v<value> ordering <name>
fence ordering <name>
v27 = volatile_load <type> v<ptr>
volatile_store v<ptr>, v<value>
```

Ordering names: `monotonic acquire release acqrel seqcst` for encoded
values 0 through 4. RMW operations: `xchg add sub nand and or xor
max min umax umin` for the encoded values 0 through 10; the frontend
produces only `add sub and or xor` (encoded 1 through 5) in flags
bits 8..15.

### 5.9 Ownership markers

```
v28 = copy_value <type> v1
v29 = move_value <type> v1
v30 = drop_owned v1
```

`drop_owned` defines its unit-typed result like every other value
definition; unit results are never used as operands.

## 6. Protocols encoded by the format

### 6.1 Checked-arithmetic panic protocol

Each `checked_*` instruction defines both its result and its `aux`
trap flag. `checked_add/sub/mul` produce the wrapped result plus an
overflow flag; `checked_div/checked_rem` produce the quotient or
remainder plus a divisor-is-zero flag; `checked_shl/checked_shr`
produce the shifted value plus a shift-excess flag. The frontend
branches on `aux` into a per-function panic block holding
`const_int <reason>` feeding `call_extern void callee 0` and ending in
`unreachable`. Reason constants: 1 overflow, 2 divide by zero, 3
shift excess.

### 6.2 Join-cell protocol

An `alloca` with `result_cell` receives exactly one `store` with
`result_store` on every edge into its merge block, and the merge
block opens with a single `load` of that cell, which the backend
lowers to a phi node. Result cells are hoisted to the entry block so
the cell pointer dominates every edge store.

### 6.3 Effects mask

The function header carries `effects 0x<hex>` using the frontend
bit assignment: bit 0 `io`, bit 1 `alloc`, bit 2 `panic`, bit 3
`atomic`, bit 4 `volatile`, bit 5 `block`, bit 6 `unsafe`.

## 7. Validation performed by WPSO on load

The WPSO TIR frontend adapter validates a loaded TIR-TXT-1 file
before optimization, per the WPSO design's IR-input obligations. The
checks are: header and section structure; unique value ids; per-opcode
operand shape and flag legality; `aux` present exactly on `checked_*`
instructions; well-formed blocks (single trailing terminator, defined
branch targets, defined callee indices); defined operands with a
def-before-use order inside the function; entry-block dominance of
allocas referenced by join cells; join-cell store coverage on merge
block edges. A file failing validation is rejected with a diagnostic
naming the record and the failed check.
