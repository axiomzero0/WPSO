//! The optimization job report.
//!
//! # How It Works
//!
//! [`JobReport`] aggregates the per-function statistics the rebuild
//! produced and renders them as plain text: the input and output
//! instruction counts, per-rule application counts, budget
//! exhaustion, saturation completeness, branch folds, and the
//! acceptance-gate outcome. Rendering is deterministic: identical
//! runs render identical text.
//!
//! Claims discipline follows the WPSO design's reporting rules: the
//! report states what was verified (the rule catalog, congruence,
//! and the acceptance gate) and what was searched (per-block budgets
//! and saturation status); it never states optimality.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::rebuild::{FunctionReport, RebuiltModule, rebuild_module};
use wpso_core::config::JobConfig;
use wpso_tir::model::Module;

/// One function's outcome summary.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FunctionSummary {
    /// The function's display name.
    pub name: String,
    /// Baseline instruction count.
    pub baseline_instructions: usize,
    /// Rebuilt instruction count.
    pub rebuilt_instructions: usize,
    /// Saturation statistics per block.
    pub block_stats: Vec<crate::saturation::SaturationStats>,
    /// Branch folds applied.
    pub branch_folds: usize,
}

/// The whole job's report.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct JobReport {
    /// One summary per function, in module order.
    pub functions: Vec<FunctionSummary>,
    /// Whether the acceptance gate admitted the rebuilt module.
    pub admitted: bool,
    /// The gate's failure message when not admitted.
    pub gate_error: Option<String>,
    /// Total rule applications across the job.
    pub total_applications: usize,
}

/// Runs one optimization job: rebuild every function under the
/// configuration, run the acceptance gate, and assemble the report.
///
/// Returns the rebuilt module, the baseline module, and the report;
/// the caller keeps the baseline when `report.admitted` is false.
#[must_use]
pub fn optimize(module: &Module, config: &JobConfig) -> (Module, JobReport) {
    let rebuilt: RebuiltModule = rebuild_module(module, config);
    let gate = crate::gate::admit(
        module,
        &rebuilt.module,
        &rebuilt.value_maps,
        config.validation.rounds,
        config.validation.seed,
    );
    let (admitted, gate_error) = match gate {
        Ok(()) => (true, None),
        Err(error) => (false, Some(error.to_string())),
    };
    let mut functions = Vec::with_capacity(rebuilt.module.functions.len());
    for (index, report) in rebuilt.function_reports.iter().enumerate() {
        functions.push(summarize(module, &rebuilt.module, index, report));
    }
    let total_applications: usize = rebuilt
        .function_reports
        .iter()
        .flat_map(|report| &report.block_stats)
        .map(|stats| stats.applications)
        .sum();
    let job_report = JobReport {
        functions,
        admitted,
        gate_error,
        total_applications,
    };
    (rebuilt.module, job_report)
}

fn summarize(
    baseline: &Module,
    rebuilt: &Module,
    index: usize,
    report: &FunctionReport,
) -> FunctionSummary {
    let baseline_function = &baseline.functions[index];
    let rebuilt_function = &rebuilt.functions[index];
    let baseline_instructions: usize = baseline_function
        .blocks
        .iter()
        .map(|b| b.instructions.len())
        .sum();
    let rebuilt_instructions: usize = rebuilt_function
        .blocks
        .iter()
        .map(|b| b.instructions.len())
        .sum();
    FunctionSummary {
        name: baseline.name(baseline_function.name_id),
        baseline_instructions,
        rebuilt_instructions,
        block_stats: report.block_stats.clone(),
        branch_folds: report.branch_folds,
    }
}

impl JobReport {
    /// Renders the report as plain text.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::with_capacity(1024);
        let _ = writeln!(out, "WPSO optimization report");
        let _ = writeln!(out, "=======================");
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Acceptance gate: {}",
            if self.admitted {
                "admitted"
            } else {
                "rejected"
            }
        );
        if let Some(error) = &self.gate_error {
            let _ = writeln!(out, "Gate failure: {error}");
        }
        let _ = writeln!(out, "Total rule applications: {}", self.total_applications);
        for function in &self.functions {
            let _ = writeln!(out);
            let _ = writeln!(out, "fn {} ({}):", function.name, function.name);
            let _ = writeln!(
                out,
                "  instructions: {} -> {}",
                function.baseline_instructions, function.rebuilt_instructions
            );
            let _ = writeln!(out, "  branch folds: {}", function.branch_folds);
            for (block_index, stats) in function.block_stats.iter().enumerate() {
                let _ = writeln!(out, "  block {block_index}:");
                let _ = writeln!(
                    out,
                    "    applications: {}, iterations: {}, nodes: {}, classes: {}",
                    stats.applications, stats.iterations, stats.nodes, stats.classes
                );
                let status = if stats.outcome.is_saturated() {
                    "saturated"
                } else {
                    "incomplete (budget reached)"
                };
                let _ = writeln!(out, "    saturation: {status}");
                for (rule, count) in &stats.per_rule {
                    let _ = writeln!(out, "    {rule}: {count}");
                }
            }
        }
        out
    }

    /// The per-rule application counts aggregated over the job, in
    /// rule order of first application.
    #[must_use]
    pub fn rule_totals(&self) -> BTreeMap<String, usize> {
        let mut totals = BTreeMap::new();
        for function in &self.functions {
            for stats in &function.block_stats {
                for (rule, count) in &stats.per_rule {
                    *totals.entry((*rule).to_string()).or_insert(0) += count;
                }
            }
        }
        totals
    }
}
