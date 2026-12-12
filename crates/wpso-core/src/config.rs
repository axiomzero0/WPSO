//! Job configuration: budgets, objective weights, and validation
//! settings, validated on construction.
//!
//! # How It Works
//!
//! [`JobConfig`] carries every tunable of one optimization job. The
//! [`default`](JobConfig::default) values are the documented baseline;
//! [`validate`](JobConfig::validate) rejects zero limits and
//! inconsistent settings with a [`ConfigError`] naming the field.
//!
//! # Why It Works
//!
//! The budgets implement the WPSO design's search-space control
//! (section 13.9) and adaptive budget policy (section 15): each block's
//! e-graph is bounded by node and rule-application limits, the whole
//! module by a total-application cap, and exhaustion is reported as an
//! incomplete search rather than concealed. All limits are data, not
//! scattered constants, per the repository's configuration rule.
//!
//! # Performance
//!
//! Validation is O(1); the config is read once per job and then
//! shared immutably.

/// A rejected job configuration, naming the field and the reason.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ConfigError {
    /// The rejected field.
    pub field: &'static str,
    /// Why it was rejected.
    pub reason: String,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "config field {}: {}", self.field, self.reason)
    }
}

impl std::error::Error for ConfigError {}

/// The analytic cost weights of the extraction objective, in arbitrary
/// cost units per materialized instruction. The baseline values are
/// static issue-port assumptions for a contemporary out-of-order core;
/// they are deliberately simple and documented as estimates, not
/// measurements.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CostWeights {
    /// Integer constants and bool/char constants.
    pub const_int: u32,
    /// Integer add, subtract, bitwise, shift, compare, logical,
    /// select, and cast opcodes.
    pub int_simple: u32,
    /// Integer multiply.
    pub int_mul: u32,
    /// Integer divide and remainder.
    pub int_div: u32,
    /// Checked add, subtract, and shift (result plus flag).
    pub checked_simple: u32,
    /// Checked multiply.
    pub checked_mul: u32,
    /// Checked divide and remainder.
    pub checked_div: u32,
    /// Float constants and float arithmetic.
    pub float_op: u32,
    /// Loads, calls, and ownership markers, counted when their results
    /// feed optimized values.
    pub opaque_leaf: u32,
}

impl Default for CostWeights {
    fn default() -> Self {
        Self {
            const_int: 1,
            int_simple: 1,
            int_mul: 3,
            int_div: 10,
            checked_simple: 2,
            checked_mul: 4,
            checked_div: 10,
            float_op: 2,
            opaque_leaf: 1,
        }
    }
}

/// The budgets of one optimization job. Exhausting a budget is an
/// ordinary outcome that marks the affected search incomplete.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Budgets {
    /// Maximum e-nodes in one block's e-graph.
    pub max_nodes_per_block: usize,
    /// Maximum rule applications in one block's saturation.
    pub max_rule_applications_per_block: usize,
    /// Maximum e-graph rebuild iterations in one block.
    pub max_iterations_per_block: usize,
    /// Maximum rule applications across the whole module.
    pub max_total_rule_applications: usize,
    /// Maximum e-nodes across the whole module.
    pub max_total_nodes: usize,
}

impl Default for Budgets {
    fn default() -> Self {
        Self {
            max_nodes_per_block: 4096,
            max_rule_applications_per_block: 8192,
            max_iterations_per_block: 16,
            max_total_rule_applications: 1 << 20,
            max_total_nodes: 1 << 22,
        }
    }
}

/// The differential-validation settings: the number of random input
/// tuples drawn per optimized block and the deterministic seed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Validation {
    /// Random input tuples per optimized block.
    pub rounds: u32,
    /// Deterministic seed; identical inputs produce identical runs.
    pub seed: u64,
}

impl Default for Validation {
    fn default() -> Self {
        Self {
            rounds: 256,
            seed: 0x5750_534F_5445_5354,
        }
    }
}

/// One optimization job's configuration.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct JobConfig {
    /// Saturation budgets.
    pub budgets: Budgets,
    /// Extraction objective weights.
    pub weights: CostWeights,
    /// Differential-validation settings.
    pub validation: Validation,
}

impl JobConfig {
    /// Validates the configuration.
    ///
    /// # Errors
    ///
    /// Returns a [`ConfigError`] naming the first rejected field:
    /// budgets must be nonzero, validation rounds nonzero, and cost
    /// weights nonzero.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let budgets = &self.budgets;
        if budgets.max_nodes_per_block == 0 {
            return Err(ConfigError {
                field: "budgets.max_nodes_per_block",
                reason: "must be nonzero".to_string(),
            });
        }
        if budgets.max_rule_applications_per_block == 0 {
            return Err(ConfigError {
                field: "budgets.max_rule_applications_per_block",
                reason: "must be nonzero".to_string(),
            });
        }
        if budgets.max_iterations_per_block == 0 {
            return Err(ConfigError {
                field: "budgets.max_iterations_per_block",
                reason: "must be nonzero".to_string(),
            });
        }
        if budgets.max_total_rule_applications == 0 {
            return Err(ConfigError {
                field: "budgets.max_total_rule_applications",
                reason: "must be nonzero".to_string(),
            });
        }
        if budgets.max_total_nodes == 0 {
            return Err(ConfigError {
                field: "budgets.max_total_nodes",
                reason: "must be nonzero".to_string(),
            });
        }
        if self.validation.rounds == 0 {
            return Err(ConfigError {
                field: "validation.rounds",
                reason: "must be nonzero".to_string(),
            });
        }
        let weights = &self.weights;
        for (field, value) in [
            ("weights.const_int", weights.const_int),
            ("weights.int_simple", weights.int_simple),
            ("weights.int_mul", weights.int_mul),
            ("weights.int_div", weights.int_div),
            ("weights.checked_simple", weights.checked_simple),
            ("weights.checked_mul", weights.checked_mul),
            ("weights.checked_div", weights.checked_div),
            ("weights.float_op", weights.float_op),
            ("weights.opaque_leaf", weights.opaque_leaf),
        ] {
            if value == 0 {
                return Err(ConfigError {
                    field,
                    reason: "cost weights must be nonzero".to_string(),
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_validates() {
        assert!(JobConfig::default().validate().is_ok());
    }

    #[test]
    fn rejects_zero_node_budget() {
        let mut config = JobConfig::default();
        config.budgets.max_nodes_per_block = 0;
        let error = config.validate().expect_err("zero budget rejected");
        assert_eq!(error.field, "budgets.max_nodes_per_block");
    }

    #[test]
    fn rejects_zero_validation_rounds() {
        let mut config = JobConfig::default();
        config.validation.rounds = 0;
        let error = config.validate().expect_err("zero rounds rejected");
        assert_eq!(error.field, "validation.rounds");
    }

    #[test]
    fn rejects_zero_weight() {
        let mut config = JobConfig::default();
        config.weights.int_div = 0;
        let error = config.validate().expect_err("zero weight rejected");
        assert_eq!(error.field, "weights.int_div");
    }
}
