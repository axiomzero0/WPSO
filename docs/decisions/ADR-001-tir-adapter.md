# ADR-001: TIR-TXT-1 as the input adapter

The Tether compiler builds TIR in memory with no serialization.
Decision: a line-oriented textual projection of the TIR structures
and protocols (docs/tir-text-format.md) plus a bridge dump tool that
links the LLVM-free tether frontend and prints it. Full opcode
coverage; round-trip identity tested; no C++ dependency at run time.
