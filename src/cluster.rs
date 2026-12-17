use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::model::Evaluation;
use crate::model::Run;
use serde::Serialize;

pub const EMBEDDING_DIMENSIONS: usize = 128;

pub trait EmbeddingProvider {
    fn embed(&self, run: &Run) -> Result<Vec<f64>, String>;
}

#[derive(Default)]
pub struct HashEmbeddingProvider;

impl EmbeddingProvider for HashEmbeddingProvider {
    fn embed(&self, run: &Run) -> Result<Vec<f64>, String> {
        Ok(embedding(run))
    }
}

pub fn embedding(run: &Run) -> Vec<f64> {
    let text = format!(
        "{} {} {} {} {} {}",
        run.kind,
        run.status,
        run.intent.as_deref().unwrap_or(""),
        run.user_input,
        run.steps
            .iter()
            .map(|step| format!("{} {}", step.name, step.tool))
            .collect::<Vec<_>>()
            .join(" "),
        run.corrections
            .iter()
            .map(|item| item.message.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    );
    let mut vector = vec![0.0; EMBEDDING_DIMENSIONS];
    for token in text
        .to_ascii_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
    {
        let mut hasher = DefaultHasher::new();
        token.hash(&mut hasher);
        let hash = hasher.finish();
        let index = (hash as usize) % EMBEDDING_DIMENSIONS;
        let sign = if (hash >> 63) == 0 { 1.0 } else { -1.0 };
        vector[index] += sign;
    }
    let magnitude = vector.iter().map(|value| value * value).sum::<f64>().sqrt();
    if magnitude > 0.0 {
        for value in &mut vector {
            *value /= magnitude;
        }
    }
    vector
}

pub fn cosine(left: &[f64], right: &[f64]) -> f64 {
    left.iter().zip(right).map(|(a, b)| a * b).sum()
}

pub fn classify(run: &Run, anchors: &[Run], pass: bool) -> String {
    let vector = embedding(run);
    let closest = anchors
        .iter()
        .filter(|anchor| anchor.id != run.id)
        .map(|anchor| cosine(&vector, &embedding(anchor)))
        .fold(0.0_f64, f64::max);
    if anchors.iter().all(|anchor| anchor.id == run.id) {
        return "known".into();
    }
    if pass {
        if closest >= 0.85 {
            "known".into()
        } else {
            "drift".into()
        }
    } else if closest >= 0.75 {
        "hotspot".into()
    } else {
        "drift".into()
    }
}

#[derive(Debug, Serialize)]
pub struct ClusterGroup {
    pub intent: String,
    pub runs: usize,
    pub pass_rate: f64,
    pub drift_count: usize,
    pub emerging: bool,
    pub regression_hotspot: bool,
}

pub fn summary(
    runs: &[Run],
    evaluations: &[Evaluation],
    now: u64,
    min_volume: usize,
    drop_fraction: f64,
) -> Vec<ClusterGroup> {
    let by_id: std::collections::BTreeMap<_, _> = evaluations
        .iter()
        .map(|evaluation| (evaluation.run_id.as_str(), evaluation))
        .collect();
    let mut groups = std::collections::BTreeMap::<String, Vec<&Run>>::new();
    for run in runs {
        if crate::store::run_unix_seconds(&run.timestamp)
            .is_some_and(|time| time >= now.saturating_sub(14 * 86_400) && time <= now)
        {
            let intent = run.intent.clone().unwrap_or_else(|| {
                if run.kind.is_empty() {
                    "unknown".into()
                } else {
                    run.kind.clone()
                }
            });
            groups.entry(intent).or_default().push(run);
        }
    }
    groups.into_iter().map(|(intent,runs)| {
                let current = runs.iter().copied().filter(|run| crate::store::run_unix_seconds(&run.timestamp).is_some_and(|time| time >= now.saturating_sub(7*86_400))).collect::<Vec<_>>();
                let previous = runs.iter().copied().filter(|run| crate::store::run_unix_seconds(&run.timestamp).is_some_and(|time| time < now.saturating_sub(7*86_400))).collect::<Vec<_>>();
                let rate = |items:&[&Run]| {
                    if items.is_empty() { None } else { Some(items.iter().filter(|run| by_id.get(run.id.as_str()).is_some_and(|evaluation| evaluation.pass)).count() as f64 / items.len() as f64) }
                };
                let current_rate = rate(&current);
                let previous_rate = rate(&previous);
                let drift_count = current.iter().filter(|run| by_id.get(run.id.as_str()).is_some_and(|evaluation| evaluation.cluster == "drift")).count();
                ClusterGroup { intent, runs:current.len(), pass_rate:current_rate.unwrap_or(0.0), drift_count, emerging:drift_count>=min_volume, regression_hotspot:matches!((previous_rate,current_rate),(Some(previous),Some(current)) if previous-current>=drop_fraction) }
            }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RunMetrics;
    use serde_json::Value;

    fn run(name: &str) -> Run {
        Run {
            id: name.into(),
            timestamp: String::new(),
            kind: "agent".into(),
            status: "ok".into(),
            intent: None,
            edge: false,
            user_input: Value::Null,
            steps: Vec::new(),
            corrections: Vec::new(),
            signals: Vec::new(),
            attributes: Value::Null,
            expected: Value::Null,
            actual: Value::Null,
            metrics: RunMetrics::default(),
            authorization_violations: 0,
            canonical: true,
        }
    }

    #[test]
    fn deterministic_embeddings_are_normalized() {
        let left = embedding(&run("same"));
        let right = embedding(&run("same"));
        assert_eq!(left, right);
        assert!((left.iter().map(|x| x * x).sum::<f64>() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn empty_zero_text_is_safe() {
        let zero = embedding(&run(""));
        assert!(zero.iter().all(|value| value.is_finite()));
    }
}
