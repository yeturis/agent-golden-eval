use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Run {
    pub id: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub intent: Option<String>,
    #[serde(default)]
    pub edge: bool,
    #[serde(default)]
    pub user_input: Value,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub corrections: Vec<Correction>,
    #[serde(default)]
    pub signals: Vec<ProductionSignal>,
    #[serde(default)]
    pub attributes: Value,
    #[serde(default)]
    pub expected: Value,
    #[serde(default)]
    pub actual: Value,
    #[serde(default)]
    pub metrics: RunMetrics,
    #[serde(default)]
    pub authorization_violations: usize,
    #[serde(default)]
    pub canonical: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ProductionSignal {
    pub kind: String,
    #[serde(default)]
    pub timestamp: String,
    #[serde(default)]
    pub trace_id: String,
    #[serde(default)]
    pub span_id: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub evidence: Value,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Step {
    pub name: String,
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub principal: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub input_schema: Value,
    #[serde(default)]
    pub output: Value,
    #[serde(default)]
    pub expected_schema: Value,
    #[serde(default)]
    pub expected_grounding: Vec<String>,
    #[serde(default)]
    pub expected_principals: Vec<String>,
    #[serde(default)]
    pub numeric_expected: Option<f64>,
    #[serde(default)]
    pub numeric_tolerance: Option<f64>,
    #[serde(default)]
    pub sequence: u64,
    #[serde(default)]
    pub cost: f64,
    #[serde(default)]
    pub latency_ms: u64,
    #[serde(default)]
    pub retries: u64,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub http_status: Option<u16>,
    #[serde(default)]
    pub aborted: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct RunMetrics {
    #[serde(default)]
    pub step_limit: usize,
    #[serde(default)]
    pub cost_limit: f64,
    #[serde(default)]
    pub latency_limit_ms: u64,
    #[serde(default)]
    pub token_limit: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Correction {
    pub message: String,
    #[serde(default)]
    pub expected: Value,
    #[serde(default)]
    pub actual: Value,
    #[serde(default)]
    pub approved: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AssertionResult {
    pub assertion: String,
    pub pass: bool,
    pub details: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Evaluation {
    pub run_id: String,
    pub pass: bool,
    pub assertions: Vec<AssertionResult>,
    #[serde(default)]
    pub failures: Vec<String>,
    pub cluster: String,
    pub tier2_used: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier2_result: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub kit_version: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    pub retention_days: u64,
    pub cap: usize,
    pub strata: Strata,
    #[serde(default)]
    pub ingestion: Value,
    #[serde(default)]
    pub assertions: Value,
    pub graduation: Graduation,
    pub tier2_budget: usize,
    pub implicit_failure_retry_seconds: u64,
    pub dag_expected_order: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            kit_version: None,
            agent_id: None,
            retention_days: 30,
            cap: 1000,
            strata: Strata::default(),
            ingestion: Value::Null,
            assertions: Value::Null,
            graduation: Graduation::default(),
            tier2_budget: 100,
            implicit_failure_retry_seconds: 60,
            dag_expected_order: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Strata {
    pub happy_paths: u8,
    pub failures_and_corrections: u8,
    pub edge_cases: u8,
}

impl Default for Strata {
    fn default() -> Self {
        Self {
            happy_paths: 40,
            failures_and_corrections: 40,
            edge_cases: 20,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Graduation {
    pub minimum_runs: usize,
    pub minimum_pass_rate: f64,
    pub minimum_canonical_path_rate: f64,
    pub window_days: u64,
    pub allowed_unauthorized_violations: usize,
    pub max_sequence_variance: f64,
}

impl Default for Graduation {
    fn default() -> Self {
        Self {
            minimum_runs: 500,
            minimum_pass_rate: 0.98,
            minimum_canonical_path_rate: 0.95,
            window_days: 30,
            allowed_unauthorized_violations: 0,
            max_sequence_variance: 0.0,
        }
    }
}
