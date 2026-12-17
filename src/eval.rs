use crate::cluster;
use crate::model::{AssertionResult, Config, Evaluation, Run, Step};
use serde_json::Value;

pub trait Tier2Judge {
    fn judge(&self, run: &Run, evaluation: &Evaluation) -> Result<String, String>;
}

pub struct CommandTier2Judge {
    pub command: std::path::PathBuf,
}

impl Tier2Judge for CommandTier2Judge {
    fn judge(&self, run: &Run, evaluation: &Evaluation) -> Result<String, String> {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        let mut child = Command::new(&self.command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| error.to_string())?;
        let mut stdin = child.stdin.take().ok_or("judge stdin unavailable")?;
        serde_json::to_writer(
            &mut stdin,
            &serde_json::json!({"run":run,"evaluation":evaluation}),
        )
        .map_err(|error| error.to_string())?;
        stdin.flush().map_err(|error| error.to_string())?;
        drop(stdin);
        let output = child
            .wait_with_output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into());
        }
        String::from_utf8(output.stdout).map_err(|error| error.to_string())
    }
}

#[derive(Default)]
pub struct UnavailableTier2Judge;

impl Tier2Judge for UnavailableTier2Judge {
    fn judge(&self, _run: &Run, _evaluation: &Evaluation) -> Result<String, String> {
        Err("tier-2 judge provider is not configured; local evaluation remains available".into())
    }
}

pub fn evaluate(
    run: &Run,
    config: &Config,
    anchors: &[Run],
    tier2_budget: &mut usize,
) -> Evaluation {
    let assertions = vec![
        dag_order(run, config),
        schema_grounding(run),
        principal_propagation(run),
        numeric_entailment(run),
        operational_limits(run, config),
    ];
    let correction_failures: Vec<String> = run
        .corrections
        .iter()
        .filter(|correction| !correction.approved)
        .map(|correction| format!("uncleared correction: {}", correction.message))
        .collect();
    let mut failures = assertions
        .iter()
        .filter(|result| !result.pass)
        .map(|result| result.details.clone())
        .collect::<Vec<_>>();
    failures.extend(correction_failures);
    let pass = failures.is_empty();
    let subjective =
        run.kind == "subjective" || run.attributes.get("subjective") == Some(&Value::Bool(true));
    let tier2_used = (!pass || subjective) && *tier2_budget < config.tier2_budget;
    if tier2_used {
        *tier2_budget += 1;
    }
    Evaluation {
        run_id: run.id.clone(),
        pass,
        assertions,
        failures,
        cluster: cluster::classify(run, anchors, pass),
        tier2_used,
        tier2_result: None,
    }
}

fn result(assertion: &str, failures: Vec<String>) -> AssertionResult {
    AssertionResult {
        assertion: assertion.into(),
        pass: failures.is_empty(),
        details: if failures.is_empty() {
            "pass".into()
        } else {
            failures.join("; ")
        },
    }
}

fn dag_order(run: &Run, config: &Config) -> AssertionResult {
    let mut failures = Vec::new();
    let actual = run
        .steps
        .iter()
        .map(|step| step.name.as_str())
        .collect::<Vec<_>>();
    if !config.dag_expected_order.is_empty() {
        let expected = config
            .dag_expected_order
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        if actual != expected {
            failures.push(format!("DAG order {actual:?} != {expected:?}"));
        }
    }
    let mut previous = None;
    for step in &run.steps {
        if let Some(value) = previous
            && step.sequence < value
        {
            failures.push(format!("step {} has decreasing sequence", step.name));
        }
        previous = Some(step.sequence);
    }
    let mut seen = std::collections::BTreeSet::new();
    for step in &run.steps {
        if let Some(parent) = &step.parent
            && !parent.is_empty()
            && !seen.contains(parent)
        {
            failures.push(format!(
                "step {} has missing or later parent {parent}",
                step.name
            ));
        }
        seen.insert(step.name.clone());
    }
    if config.dag_expected_order.is_empty() {
        let mut read_seen = false;
        for step in &run.steps {
            let tool = step.tool.to_ascii_lowercase();
            if ["get", "read", "fetch", "list", "lookup", "query"]
                .iter()
                .any(|verb| tool.contains(verb))
            {
                read_seen = true;
            }
            if !read_seen
                && ["write", "update", "delete", "send", "create"]
                    .iter()
                    .any(|verb| tool.contains(verb))
            {
                failures.push(format!(
                    "{} writes before a lookup in an unconfigured DAG",
                    step.name
                ));
            }
        }
    }
    result("A1-dag-order", failures)
}

fn schema_grounding(run: &Run) -> AssertionResult {
    let mut failures = Vec::new();
    let mut prior = Vec::new();
    for step in &run.steps {
        if !step.input.is_null() && step.input_schema.is_null() {
            failures.push(format!("{} input schema is missing", step.name));
        }
        if !step.input_schema.is_null() && !schema_matches(&step.input_schema, &step.input) {
            failures.push(format!(
                "{} input does not match expected schema",
                step.name
            ));
        }
        if !schema_matches(&step.expected_schema, &step.output) {
            failures.push(format!(
                "{} output does not match expected schema",
                step.name
            ));
        }
        let output = step.output.to_string();
        for grounding in &step.expected_grounding {
            if !output.contains(grounding) {
                failures.push(format!(
                    "{} output is missing grounding {grounding:?}",
                    step.name
                ));
            }
        }
        if !run.user_input.is_null() {
            let mut context = Vec::new();
            collect_strings(&run.user_input, &mut context);
            for value in &prior {
                collect_strings(value, &mut context);
            }
            let mut inputs = Vec::new();
            collect_strings(&step.input, &mut inputs);
            for value in inputs {
                if !context.iter().any(|known| known == &value) {
                    failures.push(format!("{} input string {value:?} is not grounded in user input or prior tool output", step.name));
                }
            }
        }
        prior.push(step.output.clone());
    }
    result("A2-schema-grounding", failures)
}

fn schema_matches(schema: &Value, value: &Value) -> bool {
    match schema {
        Value::Null => true,
        Value::Bool(required) => *required,
        Value::String(kind) => match kind.as_str() {
            "string" => value.is_string(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "array" => value.is_array(),
            "object" => value.is_object(),
            "null" => value.is_null(),
            _ => true,
        },
        Value::Object(object)
            if [
                "type",
                "properties",
                "required",
                "additionalProperties",
                "items",
                "enum",
                "allOf",
                "anyOf",
                "oneOf",
            ]
            .iter()
            .any(|key| object.contains_key(*key)) =>
        {
            let kind = object.get("type").and_then(Value::as_str);
            if kind.is_some_and(|kind| {
                !matches!(
                    (kind, value),
                    ("object", Value::Object(_))
                        | ("array", Value::Array(_))
                        | ("string", Value::String(_))
                        | ("number", Value::Number(_))
                        | ("integer", Value::Number(_))
                        | ("boolean", Value::Bool(_))
                        | ("null", Value::Null)
                )
            }) {
                return false;
            }
            if kind == Some("integer") && value.as_i64().is_none() && value.as_u64().is_none() {
                return false;
            }
            if let Some(options) = object.get("enum").and_then(Value::as_array) {
                if !options.contains(value) {
                    return false;
                }
            }
            if let Some(options) = object.get("allOf").and_then(Value::as_array)
                && !options.iter().all(|option| schema_matches(option, value))
            {
                return false;
            }
            if let Some(options) = object.get("anyOf").and_then(Value::as_array)
                && !options.iter().any(|option| schema_matches(option, value))
            {
                return false;
            }
            if let Some(options) = object.get("oneOf").and_then(Value::as_array)
                && options
                    .iter()
                    .filter(|option| schema_matches(option, value))
                    .count()
                    != 1
            {
                return false;
            }
            if let (Some(properties), Some(actual)) = (
                object.get("properties").and_then(Value::as_object),
                value.as_object(),
            ) {
                let required = object.get("required").and_then(Value::as_array);
                if required.is_some_and(|keys| {
                    keys.iter()
                        .filter_map(Value::as_str)
                        .any(|key| !actual.contains_key(key))
                }) {
                    return false;
                }
                if object.get("additionalProperties") == Some(&Value::Bool(false))
                    && actual.keys().any(|key| !properties.contains_key(key))
                {
                    return false;
                }
                return properties.iter().all(|(key, schema)| {
                    actual
                        .get(key)
                        .is_none_or(|candidate| schema_matches(schema, candidate))
                });
            }
            if let (Some(items), Some(actual)) = (object.get("items"), value.as_array()) {
                return actual
                    .iter()
                    .all(|candidate| schema_matches(items, candidate));
            }
            true
        }
        Value::Object(object) => {
            let Some(actual) = value.as_object() else {
                return false;
            };
            object.iter().all(|(key, expected)| {
                actual
                    .get(key)
                    .is_some_and(|candidate| schema_matches(expected, candidate))
            })
        }
        Value::Array(items) => value.as_array().is_some_and(|values| {
            items
                .iter()
                .all(|schema| values.iter().any(|value| schema_matches(schema, value)))
        }),
        _ => schema == value,
    }
}

fn principal_propagation(run: &Run) -> AssertionResult {
    let mut failures: Vec<String> = run
        .steps
        .iter()
        .filter(|step| {
            step.principal.trim().is_empty()
                || step.expected_principals.is_empty()
                || !step.expected_principals.contains(&step.principal)
        })
        .map(|step| {
            format!(
                "{} principal {:?} not authorized",
                step.name, step.principal
            )
        })
        .collect::<Vec<_>>();
    if run.authorization_violations > 0 {
        failures.push(format!(
            "{} unauthorized violation(s)",
            run.authorization_violations
        ));
    }
    result("A3-principal-propagation", failures)
}

fn numeric_entailment(run: &Run) -> AssertionResult {
    let mut failures: Vec<String> = run
        .steps
        .iter()
        .filter_map(|step| {
            let expected = step.numeric_expected?;
            let Some(actual) = numeric_value(&step.output) else {
                return Some(format!("{} numeric output is missing", step.name));
            };
            let tolerance = step.numeric_tolerance.unwrap_or(1e-9).abs();
            ((actual - expected).abs() > tolerance).then(|| {
                format!(
                    "{} numeric value {actual} differs from {expected} by more than {tolerance}",
                    step.name
                )
            })
        })
        .collect();
    if !run.actual.is_null() {
        let mut actual = Vec::new();
        collect_numbers(&run.actual, &mut actual);
        let mut evidence = Vec::new();
        for step in &run.steps {
            collect_numbers(&step.output, &mut evidence);
            if let Some(expected) = step.numeric_expected {
                evidence.push(expected);
            }
        }
        for number in actual {
            if !evidence.iter().any(|known| (known - number).abs() <= 1e-9) {
                failures.push(format!(
                    "final numeric value {number} is not grounded in tool output"
                ));
            }
        }
    }
    result("A4-numeric-entailment", failures)
}

fn collect_strings(value: &Value, values: &mut Vec<String>) {
    match value {
        Value::String(text) => values.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| collect_strings(item, values)),
        Value::Object(items) => items
            .values()
            .for_each(|item| collect_strings(item, values)),
        _ => {}
    }
}

fn collect_numbers(value: &Value, values: &mut Vec<f64>) {
    match value {
        Value::Number(number) => {
            if let Some(number) = number.as_f64() {
                values.push(number);
            }
        }
        Value::String(text) => {
            if let Ok(number) = text.replace(['$', ',', '%'], "").parse::<f64>() {
                values.push(number);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect_numbers(item, values)),
        Value::Object(items) => items
            .values()
            .for_each(|item| collect_numbers(item, values)),
        _ => {}
    }
}

fn numeric_value(value: &Value) -> Option<f64> {
    let preferred = value
        .as_f64()
        .or_else(|| value.get("value").and_then(Value::as_f64))
        .or_else(|| value.get("result").and_then(Value::as_f64))
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()));
    preferred.or_else(|| {
        let numbers = value
            .as_object()?
            .values()
            .filter_map(Value::as_f64)
            .collect::<Vec<_>>();
        if numbers.len() == 1 {
            Some(numbers[0])
        } else {
            None
        }
    })
}

fn operational_limits(run: &Run, config: &Config) -> AssertionResult {
    let mut failures = Vec::new();
    if run.metrics.step_limit > 0 && run.steps.len() > run.metrics.step_limit {
        failures.push(format!(
            "step count {} exceeds limit {}",
            run.steps.len(),
            run.metrics.step_limit
        ));
    }
    let cost = run.steps.iter().map(|step| step.cost).sum::<f64>();
    if cost.is_infinite() || cost.is_nan() {
        failures.push("total cost is not finite".into());
    } else if run.metrics.cost_limit > 0.0 && cost > run.metrics.cost_limit {
        failures.push(format!("cost {cost} exceeds {}", run.metrics.cost_limit));
    }
    let latency = run
        .steps
        .iter()
        .fold(0u64, |total, step| total.saturating_add(step.latency_ms));
    if run.metrics.latency_limit_ms > 0 && latency > run.metrics.latency_limit_ms {
        failures.push(format!(
            "latency {latency}ms exceeds {}ms",
            run.metrics.latency_limit_ms
        ));
    }
    let tokens = run
        .steps
        .iter()
        .fold(0u64, |total, step| total.saturating_add(step.tokens));
    if run.metrics.token_limit > 0 && tokens > run.metrics.token_limit {
        failures.push(format!(
            "tokens {tokens} exceeds {}",
            run.metrics.token_limit
        ));
    }
    for step in &run.steps {
        implicit_failures(step, &mut failures, config);
    }
    result("A5-step-cost-latency", failures)
}

fn implicit_failures(step: &Step, failures: &mut Vec<String>, config: &Config) {
    if step.retries > 0
        || step.latency_ms >= config.implicit_failure_retry_seconds.saturating_mul(1000)
    {
        failures.push(format!(
            "{} retried or waited at least {}s",
            step.name, config.implicit_failure_retry_seconds
        ));
    }
    if step
        .http_status
        .is_some_and(|status| (400..=599).contains(&status))
    {
        failures.push(format!(
            "{} returned HTTP {}",
            step.name,
            step.http_status.unwrap()
        ));
    }
    if step.aborted || step.output.get("aborted") == Some(&Value::Bool(true)) {
        failures.push(format!("{} aborted", step.name));
    }
    let status = step.output.get("status").and_then(Value::as_str);
    if status.is_some_and(|value| matches!(value, "aborted" | "step_limit" | "timeout")) {
        failures.push(format!("{} has status {status:?}", step.name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RunMetrics;
    use serde_json::json;

    fn step() -> Step {
        Step {
            name: "lookup".into(),
            sequence: 1,
            output: json!({"count": 3, "ground": "source-a"}),
            expected_schema: json!({"count": "number"}),
            expected_grounding: vec!["source-a".into()],
            principal: "user".into(),
            expected_principals: vec!["user".into()],
            numeric_expected: Some(3.0),
            ..Step::default()
        }
    }

    fn run() -> Run {
        Run {
            id: "run".into(),
            timestamp: String::new(),
            kind: "native".into(),
            status: "ok".into(),
            intent: None,
            edge: false,
            user_input: Value::Null,
            steps: vec![step()],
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
    fn all_five_assertions_pass_a_valid_run() {
        let evaluation = evaluate(&run(), &Config::default(), &[], &mut 0);
        assert!(evaluation.pass);
        assert_eq!(evaluation.assertions.len(), 5);
    }

    #[test]
    fn catches_each_implicit_failure_class() {
        let mut run = run();
        let step = &mut run.steps[0];
        step.retries = 1;
        step.http_status = Some(503);
        step.aborted = true;
        let evaluation = evaluate(&run, &Config::default(), &[], &mut 0);
        let details = &evaluation.assertions[4].details;
        assert!(details.contains("retried"));
        assert!(details.contains("503"));
        assert!(details.contains("aborted"));
    }

    #[test]
    fn correction_requires_approval() {
        let mut run = run();
        run.corrections.push(crate::model::Correction {
            message: "fix answer".into(),
            expected: json!(1),
            actual: json!(2),
            approved: false,
        });
        assert!(!evaluate(&run, &Config::default(), &[], &mut 0).pass);
        run.corrections[0].approved = true;
        assert!(evaluate(&run, &Config::default(), &[], &mut 0).pass);
    }

    #[test]
    fn input_schema_and_final_numeric_grounding_are_checked() {
        let mut run = run();
        run.steps[0].input_schema =
            json!({"type":"object","properties":{"id":{"type":"integer"}},"required":["id"]});
        run.steps[0].input = json!({"id":"wrong"});
        run.actual = json!({"total":999});
        let evaluation = evaluate(&run, &Config::default(), &[], &mut 0);
        assert!(!evaluation.assertions[1].pass);
        assert!(!evaluation.assertions[3].pass);
    }

    #[test]
    fn supports_common_json_schema_composition_and_enums() {
        assert!(schema_matches(&json!({"enum":["a","b"]}), &json!("a")));
        assert!(!schema_matches(&json!({"enum":["a","b"]}), &json!("c")));
        assert!(schema_matches(
            &json!({"oneOf":[{"type":"string"},{"type":"number"}]}),
            &json!(4)
        ));
        assert!(schema_matches(
            &json!({"allOf":[{"type":"number"}]}),
            &json!(4)
        ));
        assert!(schema_matches(&json!(true), &json!("anything")));
        assert!(!schema_matches(&json!(false), &json!("anything")));
    }

    #[test]
    fn tier_two_judge_is_only_called_for_selected_runs() {
        struct Judge;
        impl Tier2Judge for Judge {
            fn judge(&self, _run: &Run, _evaluation: &Evaluation) -> Result<String, String> {
                Ok("judged".into())
            }
        }
        let mut run = run();
        run.steps[0].http_status = Some(500);
        let evaluations = crate::evaluate_all_with_judge(&[run], &Config::default(), Some(&Judge));
        assert_eq!(evaluations[0].tier2_result.as_deref(), Some("judged"));
    }

    #[test]
    fn missing_numeric_output_fails_entailment() {
        let mut run = run();
        run.steps[0].output = json!({"answer": "none"});
        let evaluation = evaluate(&run, &Config::default(), &[], &mut 0);
        assert!(!evaluation.assertions[3].pass);
        assert!(evaluation.assertions[3].details.contains("missing"));
    }

    #[test]
    fn operational_totals_do_not_overflow_and_tolerance_is_non_negative() {
        let mut run = run();
        run.steps[0].latency_ms = u64::MAX;
        run.steps.push(Step {
            name: "second".into(),
            latency_ms: 1,
            principal: "user".into(),
            expected_principals: vec!["user".into()],
            ..Step::default()
        });
        let evaluation = evaluate(&run, &Config::default(), &[], &mut 0);
        assert!(!evaluation.assertions[4].details.contains("panicked"));

        run.steps.truncate(1);
        run.steps[0].numeric_tolerance = Some(-1.0);
        run.steps[0].output = json!(5.0);
        assert!(!evaluate(&run, &Config::default(), &[], &mut 0).assertions[3].pass);
    }
}
