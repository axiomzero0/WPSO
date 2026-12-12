# ADR-006: Verification strategy

Layered evidence: verified rules with mechanical per-rule property
tests; structural congruence; the emitted module re-passes the full
input verifier; a deterministic differential simulation compares
baseline and rebuilt bodies at every pinned instruction and live-out
value. The differential layer is diagnostic, not proof. The CLI is
fail-closed: any rejection writes the baseline and a nonzero exit.
