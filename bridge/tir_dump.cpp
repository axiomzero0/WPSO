// TIR-TXT-1 dump tool: runs the Tether frontend over .tth sources and
// prints the resulting Tether IR in the WPSO interchange format.
//
// Build: bridge/build.sh <path-to-tether-compiler> <output-binary>
// Usage: tir-dump <file.tth> [more.tth ...] > module.tir
#include <cstdio>
#include <memory>
#include <new>
#include <span>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include "tether/core/diag_sink.hpp"
#include "tether/core/limits.hpp"
#include "tether/ir/tir.hpp"
#include "tether/lexer/lexer.hpp"
#include "tether/parser/parser.hpp"
#include "tether/sema/borrow.hpp"
#include "tether/sema/typecheck.hpp"

namespace {

using namespace tether;

auto interner_text_resolver(void* context, std::uint32_t id, std::string_view* text) noexcept -> bool {
    auto* interner = static_cast<lexer::Interner*>(context);
    if (interner == nullptr || id > interner->size()) {
        return false;
    }
    const std::string_view view = interner->view(id);
    if (view.empty()) {
        return false;
    }
    *text = view;
    return true;
}

const char* opcode_name(ir::TirOpcode opcode) {
    using O = ir::TirOpcode;
    switch (opcode) {
    case O::const_int: return "const_int"; case O::const_float: return "const_float";
    case O::const_bool: return "const_bool"; case O::const_char: return "const_char";
    case O::load: return "load"; case O::store: return "store";
    case O::alloca_stack: return "alloca"; case O::alloca_static: return "alloca_static";
    case O::add: return "add"; case O::sub: return "sub"; case O::mul: return "mul";
    case O::div: return "div"; case O::rem: return "rem";
    case O::checked_add: return "checked_add"; case O::checked_sub: return "checked_sub";
    case O::checked_mul: return "checked_mul"; case O::checked_div: return "checked_div";
    case O::checked_rem: return "checked_rem"; case O::checked_shl: return "checked_shl";
    case O::checked_shr: return "checked_shr";
    case O::wrapping_add: return "wrapping_add"; case O::wrapping_sub: return "wrapping_sub";
    case O::wrapping_mul: return "wrapping_mul"; case O::wrapping_shl: return "wrapping_shl";
    case O::wrapping_shr: return "wrapping_shr";
    case O::bit_and: return "bit_and"; case O::bit_or: return "bit_or"; case O::bit_xor: return "bit_xor";
    case O::shift_left: return "shift_left"; case O::shift_right: return "shift_right";
    case O::cmp_eq: return "cmp_eq"; case O::cmp_ne: return "cmp_ne"; case O::cmp_lt: return "cmp_lt";
    case O::cmp_le: return "cmp_le"; case O::cmp_gt: return "cmp_gt"; case O::cmp_ge: return "cmp_ge";
    case O::logical_and: return "logical_and"; case O::logical_or: return "logical_or";
    case O::logical_not: return "logical_not"; case O::bit_not: return "bit_not"; case O::neg: return "neg";
    case O::select: return "select"; case O::branch: return "branch"; case O::cond_branch: return "cond_branch";
    case O::unreachable: return "unreachable";
    case O::call_direct: return "call_direct"; case O::call_indirect: return "call_indirect";
    case O::call_extern: return "call_extern"; case O::ret: return "ret";
    case O::cast_bitcast: return "cast_bitcast"; case O::cast_trunc: return "cast_trunc";
    case O::cast_extend: return "cast_extend"; case O::cast_inttoptr: return "cast_inttoptr";
    case O::cast_ptrtoint: return "cast_ptrtoint";
    case O::atomic_load: return "atomic_load"; case O::atomic_store: return "atomic_store";
    case O::atomic_rmw: return "atomic_rmw"; case O::fence: return "fence";
    case O::volatile_load: return "volatile_load"; case O::volatile_store: return "volatile_store";
    case O::drop_owned: return "drop_owned"; case O::copy_value: return "copy_value";
    case O::move_value: return "move_value";
    }
    return "unknown";
}

const char* type_name(sema::TypeKind kind) {
    switch (kind) {
    case sema::TypeKind::unit: return "unit"; case sema::TypeKind::never: return "never";
    case sema::TypeKind::bool_: return "bool"; case sema::TypeKind::char_: return "char";
    case sema::TypeKind::i8: return "i8"; case sema::TypeKind::i16: return "i16";
    case sema::TypeKind::i32: return "i32"; case sema::TypeKind::i64: return "i64";
    case sema::TypeKind::isize: return "isize"; case sema::TypeKind::u8: return "u8";
    case sema::TypeKind::u16: return "u16"; case sema::TypeKind::u32: return "u32";
    case sema::TypeKind::u64: return "u64"; case sema::TypeKind::usize: return "usize";
    case sema::TypeKind::f32: return "f32"; case sema::TypeKind::f64: return "f64";
    case sema::TypeKind::array: return "array"; case sema::TypeKind::struct_: return "struct";
    case sema::TypeKind::enum_: return "enum"; case sema::TypeKind::union_: return "union";
    case sema::TypeKind::ref_shared: return "ref_shared"; case sema::TypeKind::ref_mut: return "ref_mut";
    case sema::TypeKind::raw_ptr: return "raw_ptr"; case sema::TypeKind::slice: return "slice";
    case sema::TypeKind::fn_ptr: return "fn_ptr"; case sema::TypeKind::trait_object: return "trait_object";
    default: return "unit";
    }
}

std::string read_file(const char* path) {
    std::FILE* file = std::fopen(path, "rb");
    if (file == nullptr) {
        return {};
    }
    std::string data;
    char buffer[4096];
    std::size_t got = 0;
    while ((got = std::fread(buffer, 1, sizeof(buffer), file)) > 0) {
        data.append(buffer, got);
    }
    std::fclose(file);
    return data;
}

// Whether a name's bytes can appear on one line of the WPSO text
// form: well-formed UTF-8 without control characters. The
// interner's pre-seeded encoding spellings carry raw bytes that are
// not UTF-8, and those name ids resolve through the format's
// `_n<id>` fallback instead.
bool is_dumpable_text(std::string_view view) noexcept {
    if (view.empty()) {
        return false;
    }
    std::size_t i = 0;
    while (i < view.size()) {
        const unsigned char byte = static_cast<unsigned char>(view[i]);
        if (byte < 0x20U || byte == 0x7FU) {
            return false;
        }
        if (byte < 0x80U) {
            i += 1;
            continue;
        }
        std::size_t continuation = 0;
        std::uint32_t code = 0;
        std::uint32_t minimum = 0;
        if ((byte & 0xE0U) == 0xC0U) {
            continuation = 1;
            code = byte & 0x1FU;
            minimum = 0x80U;
        } else if ((byte & 0xF0U) == 0xE0U) {
            continuation = 2;
            code = byte & 0x0FU;
            minimum = 0x800U;
        } else if ((byte & 0xF8U) == 0xF0U) {
            continuation = 3;
            code = byte & 0x07U;
            minimum = 0x10000U;
        } else {
            return false;
        }
        if (i + continuation >= view.size()) {
            return false;
        }
        for (std::size_t k = 1; k <= continuation; k += 1) {
            const unsigned char next = static_cast<unsigned char>(view[i + k]);
            if ((next & 0xC0U) != 0x80U) {
                return false;
            }
            code = (code << 6U) | (next & 0x3FU);
        }
        if (code < minimum || (code >= 0xD800U && code <= 0xDFFFU) || code > 0x10FFFFU) {
            return false;
        }
        i += continuation + 1;
    }
    return true;
}

} // namespace

int main(int argc, char** argv) {
    if (argc < 2) {
        std::fprintf(stderr, "usage: %s file.tth [more.tth ...]\n", argv[0]);
        return 2;
    }
    std::vector<std::string> texts;
    for (int i = 1; i < argc; i += 1) {
        texts.push_back(read_file(argv[i]));
    }
    std::size_t arena_bytes = 1U << 24U;
    for (const std::string& text : texts) {
        arena_bytes += text.size() * 96U;
    }
    const std::unique_ptr<std::byte[]> storage(new (std::nothrow) std::byte[arena_bytes]);
    if (storage == nullptr) {
        return 4;
    }
    core::BumpArena arena{};
    arena.reserve(std::span<std::byte>(storage.get(), arena_bytes));
    core::CountingSink sink{};
    lexer::Interner interner{};
    if (!interner.reserve(arena, core::k_max_interner_entries)) {
        return 4;
    }
    std::vector<parser::Parser> parsers{};
    std::vector<ast::Module*> modules{};
    for (std::size_t index = 0; index < texts.size(); index += 1) {
        parsers.emplace_back(texts[index], arena, sink, static_cast<std::uint32_t>(index), &interner);
        ast::Module* module = parsers.back().parse_unit();
        if (module == nullptr) {
            return 5;
        }
        modules.push_back(module);
    }
    if (sink.error_count() != 0U) {
        return 1;
    }
    sema::TypeChecker checker(arena, sink);
    if (!checker.check(std::span<ast::Module* const>{modules.data(), modules.size()})
        || sink.error_count() != 0U) {
        return 1;
    }
    sema::BorrowChecker borrow_checker(arena, sink);
    if (!borrow_checker.check(checker.result()) || sink.error_count() != 0U) {
        return 1;
    }
    ir::TirBuilder tir_builder(arena, sink);
    tir_builder.set_name_text_resolver(&interner, interner_text_resolver);
    if (!tir_builder.build(checker.result()) || sink.error_count() != 0U) {
        return 1;
    }
    const ir::TirModule& module = tir_builder.result();

    std::printf("tir 1\n");
    std::uint32_t printable_names = 0;
    for (std::uint32_t id = 1; id <= interner.size(); id += 1) {
        if (is_dumpable_text(interner.view(id))) {
            printable_names += 1;
        }
    }
    std::printf("names %u\n", printable_names);
    for (std::uint32_t id = 1; id <= interner.size(); id += 1) {
        const std::string_view view = interner.view(id);
        if (!is_dumpable_text(view)) {
            continue;
        }
        std::printf("%u: %.*s\n", id, static_cast<int>(view.size()), view.data());
    }
    std::printf("structs %u\n", module.struct_count);
    for (std::uint32_t s = 0; s < module.struct_count; s += 1) {
        const ir::TirStruct& strct = *module.structs[s];
        std::printf("struct %u name %u size %llu align %u repr %s fields %u\n",
                    s, strct.name_id,
                    static_cast<unsigned long long>(strct.size_bytes), strct.alignment,
                    strct.repr == ir::k_struct_repr_packed ? "packed" : "natural",
                    strct.field_count);
    }
    std::printf("fns %u\n", module.function_count);
    for (std::uint32_t f = 0; f < module.function_count; f += 1) {
        const ir::TirFunction& fn = *module.functions[f];
        std::printf("fn %u name %u params %u -> %s effects 0x%02x%s%s\n",
                    f, fn.name_id, fn.param_count, type_name(fn.return_type.kind),
                    fn.effects_mask, fn.is_extern ? " extern" : "",
                    fn.is_exported ? " export" : "");
        for (std::uint32_t p = 0; p < fn.param_count; p += 1) {
            std::printf("param v%u: %s name %u\n", fn.params[p]->value.id,
                        type_name(fn.params[p]->value.type.kind), fn.params[p]->name_id);
        }
        std::printf("blocks %u\n", fn.block_count);
        for (std::uint32_t b = 0; b < fn.block_count; b += 1) {
            const ir::TirBlock& block = *fn.blocks[b];
            std::printf("block %u\n", block.id);
            for (std::uint32_t i = 0; i < block.instruction_count; i += 1) {
                const ir::TirInstruction& ins = *block.instructions[i];
                if (ins.result.id != 0) {
                    std::printf("v%u = ", ins.result.id);
                } else {
                    std::printf("  ");
                }
                std::printf("%s", opcode_name(ins.opcode));
                switch (ins.opcode) {
                case ir::TirOpcode::const_int:
                    std::printf(" %s %llu", type_name(ins.result.type.kind),
                                static_cast<unsigned long long>(ins.const_bits));
                    break;
                case ir::TirOpcode::const_bool:
                    std::printf(" %s", ins.const_bits != 0 ? "true" : "false");
                    break;
                case ir::TirOpcode::const_float:
                    std::printf(" %s 0x%016llx", type_name(ins.result.type.kind),
                                static_cast<unsigned long long>(ins.const_bits));
                    break;
                case ir::TirOpcode::load:
                    std::printf(" %s v%u offset %llu", type_name(ins.result.type.kind),
                                ins.lhs.id, static_cast<unsigned long long>(ins.const_bits));
                    break;
                case ir::TirOpcode::store:
                    std::printf(" v%u, v%u offset %llu", ins.lhs.id, ins.rhs.id,
                                static_cast<unsigned long long>(ins.const_bits));
                    if ((ins.flags & ir::k_flag_result_store) != 0U) {
                        std::printf(" result_store");
                    }
                    break;
                case ir::TirOpcode::alloca_stack:
                    std::printf(" %s size %llu", type_name(ins.result.type.kind),
                                static_cast<unsigned long long>(ins.const_bits));
                    if ((ins.flags & ir::k_flag_result_cell) != 0U) {
                        std::printf(" result_cell");
                    }
                    break;
                case ir::TirOpcode::atomic_load:
                    std::printf(" %s v%u ordering %u", type_name(ins.result.type.kind),
                                ins.lhs.id, ins.atomic_ordering);
                    break;
                case ir::TirOpcode::atomic_store:
                    std::printf(" v%u, v%u ordering %u", ins.lhs.id, ins.rhs.id,
                                ins.atomic_ordering);
                    break;
                case ir::TirOpcode::atomic_rmw:
                    std::printf(" %s op %u v%u, v%u ordering %u",
                                type_name(ins.result.type.kind),
                                (ins.flags & ir::k_atomic_op_mask) >> ir::k_atomic_op_shift,
                                ins.lhs.id, ins.rhs.id, ins.atomic_ordering);
                    break;
                case ir::TirOpcode::volatile_load:
                    std::printf(" %s v%u", type_name(ins.result.type.kind), ins.lhs.id);
                    break;
                case ir::TirOpcode::volatile_store:
                    std::printf(" v%u, v%u", ins.lhs.id, ins.rhs.id);
                    break;
                case ir::TirOpcode::select:
                    std::printf(" %s cond v%u, t v%u, f v%u", type_name(ins.result.type.kind),
                                ins.lhs.id, ins.rhs.id, ins.target_block);
                    break;
                case ir::TirOpcode::branch:
                    std::printf(" b%u", ins.target_block);
                    break;
                case ir::TirOpcode::cond_branch:
                    std::printf(" v%u then b%u else b%u", ins.lhs.id, ins.target_block,
                                ins.rhs.id);
                    break;
                case ir::TirOpcode::call_direct:
                case ir::TirOpcode::call_extern: {
                    if (ins.result.id != 0) {
                        std::printf(" %s", type_name(ins.result.type.kind));
                    } else {
                        std::printf(" void");
                    }
                    std::printf(" callee %u ( ", ins.callee_id);
                    for (std::uint32_t a = 0; a < ins.arg_count; a += 1) {
                        if (a != 0) std::printf(", ");
                        std::printf("v%u", ins.args[a].id);
                    }
                    std::printf(" )");
                    break;
                }
                case ir::TirOpcode::call_indirect:
                    std::printf(" %s fn v%u", type_name(ins.result.type.kind), ins.lhs.id);
                    break;
                case ir::TirOpcode::ret:
                    if (ins.arg_count != 0U) {
                        std::printf(" %s v%u", type_name(ins.args[0].type.kind),
                                    ins.args[0].id);
                    }
                    break;
                default: {
                    // The comparison opcodes' type token names the
                    // operand type, not their bool result.
                    const bool is_comparison =
                        ins.opcode == ir::TirOpcode::cmp_eq || ins.opcode == ir::TirOpcode::cmp_ne
                        || ins.opcode == ir::TirOpcode::cmp_lt || ins.opcode == ir::TirOpcode::cmp_le
                        || ins.opcode == ir::TirOpcode::cmp_gt || ins.opcode == ir::TirOpcode::cmp_ge;
                    const ir::TirTypeKind token_kind =
                        is_comparison && ins.lhs.id != 0U ? ins.lhs.type.kind : ins.result.type.kind;
                    if (ins.aux.id != 0U) {
                        std::printf(" %s v%u, v%u aux v%u", type_name(token_kind),
                                    ins.lhs.id, ins.rhs.id, ins.aux.id);
                    } else if (ins.rhs.id != 0U) {
                        std::printf(" %s v%u, v%u", type_name(token_kind),
                                    ins.lhs.id, ins.rhs.id);
                    } else if (ins.lhs.id != 0U) {
                        std::printf(" %s v%u", type_name(token_kind), ins.lhs.id);
                    }
                    break;
                }
                }
                std::printf("\n");
            }
        }
    }
    return 0;
}
