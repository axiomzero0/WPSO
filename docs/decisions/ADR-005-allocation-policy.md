# ADR-005: Bounded arenas for hot paths

All e-graph storage is reserved at construction; pushes go through
bounded arenas (capacity errors) and a capacity-reserved sorted
vector table. Saturation treats exhaustion as a budget outcome.
Allocation freedom is structural rather than instrumented: a counting
global allocator requires unsafe impl, and the workspace forbids
unsafe code.
