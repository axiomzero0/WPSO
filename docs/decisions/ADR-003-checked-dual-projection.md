# ADR-003: Checked operations as dual-projection e-nodes

A checked operation defines two values. Decision: separate symbols
Op{flag:false} and Op{flag:true} over the same operand classes; a
checked identity is two rules (one per projection, both operand
orders). Projections extract independently; a materialized checked
node defines both ids at once, tracked per node.
