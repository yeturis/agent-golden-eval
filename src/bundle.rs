use crate::model::{Config, Evaluation, Run};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct CorrectionPatch {
    pub failed_run_ids: Vec<String>,
    pub diffs: Vec<CorrectionDiff>,
    pub proposal: String,
    pub targets: Vec<String>,
    pub approved: bool,
    pub approval_required: bool,
}

#[derive(Debug, Serialize)]
pub struct CorrectionDiff {
    pub run_id: String,
    pub assertion_ids: Vec<String>,
    pub expected: serde_json::Value,
    pub actual: serde_json::Value,
    pub failures: Vec<String>,
    pub cluster: String,
}

pub fn build(runs: &[Run], evaluations: &[Evaluation]) -> CorrectionPatch {
    let by_id: std::collections::BTreeMap<_, _> = evaluations
        .iter()
        .map(|evaluation| (evaluation.run_id.as_str(), evaluation))
        .collect();
    let diffs = runs
        .iter()
        .filter_map(|run| {
            by_id
                .get(run.id.as_str())
                .map(|evaluation| (run, *evaluation))
        })
        .filter(|(_, evaluation)| !evaluation.pass)
        .map(|(run, evaluation)| CorrectionDiff {
            run_id: run.id.clone(),
            expected: if run.expected.is_null() {
                run.corrections
                    .last()
                    .map_or(serde_json::Value::Null, |item| item.expected.clone())
            } else {
                run.expected.clone()
            },
            actual: if run.actual.is_null() {
                run.corrections
                    .last()
                    .map_or(serde_json::Value::Null, |item| item.actual.clone())
            } else {
                run.actual.clone()
            },
            failures: evaluation.failures.clone(),
            assertion_ids: evaluation
                .assertions
                .iter()
                .filter(|assertion| !assertion.pass)
                .map(|assertion| assertion.assertion.clone())
                .collect(),
            cluster: evaluation.cluster.clone(),
        })
        .collect::<Vec<_>>();
    let mut targets = std::collections::BTreeSet::new();
    for diff in &diffs {
        for assertion in &diff.assertion_ids {
            if assertion.starts_with("A1") || assertion.starts_with("A2") {
                targets.insert("schema/DAG");
            }
            if assertion.starts_with("A3") {
                targets.insert("authorization policy");
            }
            if assertion.starts_with("A4") {
                targets.insert("output grounding/calculation");
            }
            if assertion.starts_with("A5") {
                targets.insert("skill/budget");
            }
        }
    }
    CorrectionPatch {
        failed_run_ids: diffs.iter().map(|diff| diff.run_id.clone()).collect(),
        diffs,
        proposal: if targets.is_empty() {
            "Review the expected/actual diff and record explicit approval.".into()
        } else {
            format!(
                "Review the expected/actual diff and propose a patch for {}; human approval is required.",
                targets.iter().copied().collect::<Vec<_>>().join(", ")
            )
        },
        targets: targets.into_iter().map(str::to_owned).collect(),
        approved: false,
        approval_required: true,
    }
}

pub fn graduation(runs: &[Run], evaluations: &[Evaluation], config: &Config) -> serde_json::Value {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() / 86_400);
    graduation_at(runs, evaluations, config, now)
}

fn graduation_at(
    runs: &[Run],
    evaluations: &[Evaluation],
    config: &Config,
    now_day: u64,
) -> serde_json::Value {
    let mut groups = std::collections::BTreeMap::<String, Vec<&Run>>::new();
    let evaluation_by_id: std::collections::BTreeMap<_, _> = evaluations
        .iter()
        .map(|evaluation| (evaluation.run_id.as_str(), evaluation))
        .collect();
    let window = config.graduation.window_days.max(30);
    let cutoff = now_day.saturating_sub(window - 1);
    for run in runs {
        if timestamp_day(&run.timestamp).is_some_and(|day| day >= cutoff && day <= now_day) {
            let key = run.intent.clone().unwrap_or_else(|| {
                if run.kind.is_empty() {
                    "unknown".into()
                } else {
                    run.kind.clone()
                }
            });
            groups.entry(key).or_default().push(run);
        }
    }
    let mut clusters = Vec::new();
    for (intent, runs) in groups {
        let count = runs.len();
        let passed = runs
            .iter()
            .filter(|run| {
                evaluation_by_id
                    .get(run.id.as_str())
                    .is_some_and(|evaluation| evaluation.pass)
            })
            .count();
        let days: std::collections::BTreeSet<_> = runs
            .iter()
            .filter_map(|run| timestamp_day(&run.timestamp))
            .collect();
        let mut paths = std::collections::BTreeMap::new();
        for run in &runs {
            let path = run
                .steps
                .iter()
                .map(|step| format!("{}:{}", step.name, step.tool))
                .collect::<Vec<_>>()
                .join(">");
            *paths.entry(path).or_insert(0usize) += 1;
        }
        let canonical = paths.values().copied().max().unwrap_or(0);
        let unauthorized: usize = runs.iter().map(|run| run.authorization_violations).sum();
        let pass_rate = if count == 0 {
            0.0
        } else {
            passed as f64 / count as f64
        };
        let canonical_rate = if count == 0 {
            0.0
        } else {
            canonical as f64 / count as f64
        };
        let ready = days.len() as u64 >= window
            && count >= config.graduation.minimum_runs
            && pass_rate >= config.graduation.minimum_pass_rate
            && canonical_rate >= config.graduation.minimum_canonical_path_rate
            && unauthorized <= config.graduation.allowed_unauthorized_violations;
        clusters.push(serde_json::json!({"intent":intent,"ready":ready,"runs":count,"days":days.len(),"pass_rate":pass_rate,"canonical_path_rate":canonical_rate,"unauthorized_violations":unauthorized}));
    }
    let ready = clusters.iter().any(|cluster| cluster["ready"] == true);
    serde_json::json!({
        "ready": ready,
        "human_approval_required": true,
        "window_days": window,
        "clusters": clusters
    })
}

fn timestamp_day(timestamp: &str) -> Option<u64> {
    crate::store::run_unix_seconds(timestamp).map(|seconds| seconds / 86_400)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AssertionResult, RunMetrics};

    #[test]
    fn empty_evaluation_is_not_graduated() {
        assert_eq!(graduation(&[], &[], &Config::default())["ready"], false);
    }

    #[test]
    fn graduation_requires_thirty_distinct_days_and_a_stable_path() {
        let mut config = Config::default();
        config.graduation.minimum_runs = 2;
        let mut runs = Vec::new();
        let mut evaluations = Vec::new();
        for day in 0..30 {
            let run = Run {
                id: day.to_string(),
                timestamp: (day * 86_400).to_string(),
                kind: "invoice".into(),
                status: "ok".into(),
                intent: None,
                edge: false,
                user_input: serde_json::Value::Null,
                steps: Vec::new(),
                corrections: Vec::new(),
                signals: Vec::new(),
                attributes: serde_json::Value::Null,
                expected: serde_json::Value::Null,
                actual: serde_json::Value::Null,
                metrics: RunMetrics::default(),
                authorization_violations: 0,
                canonical: true,
            };
            evaluations.push(Evaluation {
                run_id: run.id.clone(),
                pass: true,
                assertions: Vec::<AssertionResult>::new(),
                failures: Vec::new(),
                cluster: "known".into(),
                tier2_used: false,
                tier2_result: None,
            });
            runs.push(run);
        }
        assert_eq!(
            graduation_at(&runs, &evaluations, &config, 29)["ready"],
            true
        );
        assert_eq!(
            graduation_at(&runs[..29], &evaluations[..29], &config, 29)["ready"],
            false
        );
    }

    #[test]
    fn graduation_honors_allowed_unauthorized_violation_budget() {
        let mut config = Config::default();
        config.graduation.minimum_runs = 1;
        config.graduation.allowed_unauthorized_violations = 1;
        let mut runs = Vec::new();
        let mut evaluations = Vec::new();
        for day in 0..30 {
            let run = Run {
                id: format!("run-{day}"),
                timestamp: (day * 86_400).to_string(),
                kind: "invoice".into(),
                status: "ok".into(),
                intent: None,
                edge: false,
                user_input: serde_json::Value::Null,
                steps: Vec::new(),
                corrections: Vec::new(),
                signals: Vec::new(),
                attributes: serde_json::Value::Null,
                expected: serde_json::Value::Null,
                actual: serde_json::Value::Null,
                metrics: RunMetrics::default(),
                authorization_violations: usize::from(day == 29),
                canonical: true,
            };
            evaluations.push(Evaluation {
                run_id: run.id.clone(),
                pass: true,
                assertions: Vec::<AssertionResult>::new(),
                failures: Vec::new(),
                cluster: "known".into(),
                tier2_used: false,
                tier2_result: None,
            });
            runs.push(run);
        }
        assert_eq!(
            graduation_at(&runs, &evaluations, &config, 29)["ready"],
            true
        );
    }

    #[test]
    fn graduation_uses_common_timestamp_unit_parsing() {
        assert_eq!(timestamp_day("1700000000123"), Some(19_675));
        assert_eq!(timestamp_day("1700000000123456789"), Some(19_675));
    }
}
