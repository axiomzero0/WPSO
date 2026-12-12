# ADR-004: Zero third-party dependencies

The workspace uses none; the e-graph, union-find, parser, evaluator,
and differential harness are owned data-structure code. Supply-chain
surface is empty; cargo deny enforces the empty allow list.
