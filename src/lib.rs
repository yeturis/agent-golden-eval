pub mod bundle;
pub mod cluster;
pub mod eval;
pub mod http;
pub mod ingest;
pub mod init;
pub mod model;
pub mod redact;
pub mod signals;
pub mod store;

use model::{Config, Evaluation, Run};
use serde_json::{Map, Value};

pub fn evaluate_all(runs: &[Run], config: &Config) -> Vec<Evaluation> {
    evaluate_all_with_judge(runs, config, None)
}

pub fn evaluate_all_with_judge(
    runs: &[Run],
    config: &Config,
    judge: Option<&dyn eval::Tier2Judge>,
) -> Vec<Evaluation> {
    let mut tier2_used = 0;
    runs.iter()
        .map(|run| {
            let mut evaluation = eval::evaluate(run, config, runs, &mut tier2_used);
            if evaluation.tier2_used
                && let Some(judge) = judge
            {
                evaluation.tier2_result = Some(
                    judge
                        .judge(run, &evaluation)
                        .unwrap_or_else(|error| format!("error: {error}")),
                );
            }
            evaluation
        })
        .collect()
}

pub fn load_config(path: Option<&std::path::Path>) -> Result<Config, String> {
    let Some(path) = path else {
        return Ok(Config::default());
    };
    if !path.exists() {
        return Err(format!("eval kit not found: {}", path.display()));
    }
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    if text.trim_start().starts_with('{') {
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("invalid JSON eval kit: {error}"))?;
        return config_from_object(
            value
                .as_object()
                .ok_or_else(|| "eval kit root must be a mapping".to_string())?,
        );
    }
    parse_simple_yaml(&text)
}

fn parse_simple_yaml(text: &str) -> Result<Config, String> {
    let lines = text
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .collect::<Vec<_>>();
    let tokens = yaml_tokens(&lines)?;
    let yaml = parse_yaml_tokens(&tokens, 0, 0)?.0;
    let object = yaml
        .as_object()
        .ok_or_else(|| "eval kit root must be a mapping".to_string())?;
    config_from_object(object)
}

fn config_from_object(object: &Map<String, Value>) -> Result<Config, String> {
    ensure_allowed(
        object,
        &[
            "kit_version",
            "agent_id",
            "window",
            "stratification",
            "ingestion",
            "assertions",
            "graduation",
            "retention_days",
            "cap",
            "strata",
            "tier2_budget",
            "dag_expected_order",
        ],
        "root",
    )?;
    let mut config = Config::default();
    if let Some(value) = object.get("kit_version") {
        config.kit_version = Some(
            value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string()),
        );
    }
    if let Some(value) = object.get("agent_id") {
        config.agent_id = Some(value.as_str().ok_or("agent_id must be a string")?.into());
    }
    if let Some(value) = object.get("retention_days") {
        config.retention_days = yaml_u64(value, "retention_days")?;
    }
    if let Some(window) = object.get("window") {
        let window = yaml_object(window, "window")?;
        ensure_allowed(window, &["rolling_days", "max_golden_cases"], "window")?;
        if let Some(value) = window.get("rolling_days") {
            config.retention_days = yaml_u64(value, "window.rolling_days")?;
        }
        if let Some(value) = window.get("max_golden_cases") {
            config.cap = yaml_usize(value, "window.max_golden_cases")?;
        }
    }
    if let Some(value) = object.get("cap") {
        config.cap = yaml_usize(value, "cap")?;
    }
    if let Some(value) = object.get("tier2_budget") {
        config.tier2_budget = yaml_usize(value, "tier2_budget")?;
    }
    if let Some(value) = object.get("ingestion") {
        let ingestion = yaml_object(value, "ingestion")?;
        ensure_allowed(
            ingestion,
            &[
                "source",
                "format",
                "redaction",
                "pii_redaction",
                "traces_endpoint",
                "service_name",
                "implicit_failure_retry_seconds",
            ],
            "ingestion",
        )?;
        if ingestion
            .get("pii_redaction")
            .is_some_and(|value| value != &Value::Bool(true))
        {
            return Err("ingestion.pii_redaction cannot be disabled".into());
        }
        if let Some(value) = ingestion.get("implicit_failure_retry_seconds") {
            config.implicit_failure_retry_seconds =
                yaml_u64(value, "ingestion.implicit_failure_retry_seconds")?;
        }
        config.ingestion = value.clone();
    }
    if let Some(value) = object.get("assertions") {
        let items = if let Some(assertions) = value.as_object() {
            ensure_allowed(assertions, &["tier1_deterministic"], "assertions")?;
            assertions
                .get("tier1_deterministic")
                .and_then(Value::as_array)
        } else {
            value.as_array()
        };
        if let Some(items) = items {
            for item in items {
                let id = item
                    .as_str()
                    .or_else(|| item.get("id").and_then(Value::as_str));
                let Some(id) = id else {
                    return Err("assertions entries must be IDs or objects with an id".into());
                };
                if !matches!(
                    id,
                    "A1" | "A2"
                        | "A3"
                        | "A4"
                        | "A5"
                        | "dag_order"
                        | "grounding"
                        | "principal"
                        | "numeric"
                        | "limits"
                ) {
                    return Err(format!("unknown assertion {id:?}"));
                }
            }
        } else if !value.is_null() {
            return Err("assertions must be a mapping or list".into());
        }
        config.assertions = value.clone();
    }
    if let Some(value) = object.get("dag_expected_order") {
        config.dag_expected_order = yaml_string_list(value, "dag_expected_order")?;
    }
    for key in ["stratification", "strata"] {
        if let Some(value) = object.get(key) {
            parse_strata(&mut config, yaml_object(value, key)?, key)?;
        }
    }
    if let Some(value) = object.get("graduation") {
        parse_graduation(&mut config, yaml_object(value, "graduation")?)?;
    }
    let total = usize::from(config.strata.happy_paths)
        + usize::from(config.strata.failures_and_corrections)
        + usize::from(config.strata.edge_cases);
    if total != 100 {
        return Err("stratification percentages must total 100".into());
    }
    if config.retention_days == 0 {
        return Err("retention_days must be greater than zero".into());
    }
    if config.cap == 0 {
        return Err("cap must be greater than zero".into());
    }
    if config.implicit_failure_retry_seconds == 0 {
        return Err("implicit_failure_retry_seconds must be greater than zero".into());
    }
    if !(0.0..=1.0).contains(&config.graduation.minimum_pass_rate) {
        return Err("graduation.minimum_pass_rate must be between zero and one".into());
    }
    if !(0.0..=1.0).contains(&config.graduation.minimum_canonical_path_rate) {
        return Err("graduation.minimum_canonical_path_rate must be between zero and one".into());
    }
    if !(0.0..=1.0).contains(&config.graduation.max_sequence_variance) {
        return Err("graduation.max_sequence_variance must be between zero and one".into());
    }
    Ok(config)
}

fn parse_strata(
    config: &mut Config,
    object: &Map<String, Value>,
    path: &str,
) -> Result<(), String> {
    let allowed = [
        "happy_paths",
        "failures_and_corrections",
        "edge_cases",
        "failures",
        "drift",
        "known",
    ];
    ensure_allowed(object, &allowed, path)?;
    set_u8(&mut config.strata.happy_paths, object, "happy_paths", path)?;
    set_u8(
        &mut config.strata.failures_and_corrections,
        object,
        "failures_and_corrections",
        path,
    )?;
    set_u8(&mut config.strata.edge_cases, object, "edge_cases", path)?;
    set_u8(&mut config.strata.happy_paths, object, "known", path)?;
    set_u8(
        &mut config.strata.failures_and_corrections,
        object,
        "failures",
        path,
    )?;
    set_u8(&mut config.strata.edge_cases, object, "drift", path)?;
    Ok(())
}

fn parse_graduation(config: &mut Config, object: &Map<String, Value>) -> Result<(), String> {
    ensure_allowed(
        object,
        &[
            "minimum_runs",
            "min_30d_runs",
            "minimum_pass_rate",
            "min_pass_rate",
            "minimum_canonical_path_rate",
            "window_days",
            "allowed_unauthorized_violations",
            "max_sequence_variance",
            "output_format",
        ],
        "graduation",
    )?;
    if object
        .get("output_format")
        .is_some_and(|value| value.as_str() != Some("dag-yaml"))
    {
        return Err("graduation.output_format must be dag-yaml".into());
    }
    set_usize(
        &mut config.graduation.minimum_runs,
        object,
        "minimum_runs",
        "graduation",
    )?;
    set_usize(
        &mut config.graduation.minimum_runs,
        object,
        "min_30d_runs",
        "graduation",
    )?;
    set_f64(
        &mut config.graduation.minimum_pass_rate,
        object,
        "minimum_pass_rate",
        "graduation",
    )?;
    set_f64(
        &mut config.graduation.minimum_pass_rate,
        object,
        "min_pass_rate",
        "graduation",
    )?;
    set_f64(
        &mut config.graduation.minimum_canonical_path_rate,
        object,
        "minimum_canonical_path_rate",
        "graduation",
    )?;
    set_u64(
        &mut config.graduation.window_days,
        object,
        "window_days",
        "graduation",
    )?;
    set_usize(
        &mut config.graduation.allowed_unauthorized_violations,
        object,
        "allowed_unauthorized_violations",
        "graduation",
    )?;
    set_f64(
        &mut config.graduation.max_sequence_variance,
        object,
        "max_sequence_variance",
        "graduation",
    )?;
    if object.contains_key("max_sequence_variance")
        && !object.contains_key("minimum_canonical_path_rate")
    {
        config.graduation.minimum_canonical_path_rate =
            1.0 - config.graduation.max_sequence_variance;
    }
    Ok(())
}

fn yaml_tokens<'a>(lines: &'a [&'a str]) -> Result<Vec<(usize, &'a str, usize)>, String> {
    let mut tokens = Vec::new();
    for (index, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" {
            continue;
        }
        if raw.starts_with('\t') {
            return Err(format!(
                "tabs are not valid YAML indentation at line {}",
                index + 1
            ));
        }
        let indentation = raw.len() - raw.trim_start().len();
        tokens.push((indentation, trimmed, index + 1));
    }
    Ok(tokens)
}

fn parse_yaml_tokens(
    tokens: &[(usize, &str, usize)],
    start: usize,
    requested_indent: usize,
) -> Result<(Value, usize), String> {
    if start >= tokens.len() {
        return Ok((Value::Null, start));
    }
    let indent = if requested_indent == 0 {
        tokens[start].0
    } else {
        requested_indent
    };
    if tokens[start].0 != indent {
        return Err(format!(
            "unexpected indentation at line {}",
            tokens[start].2
        ));
    }
    let is_list = tokens[start].1 == "-" || tokens[start].1.starts_with("- ");
    if is_list {
        let mut values = Vec::new();
        let mut index = start;
        while index < tokens.len() && tokens[index].0 == indent {
            let (item_indent, item, line_number) = tokens[index];
            if item != "-" && !item.starts_with("- ") {
                break;
            }
            let body = item.strip_prefix("- ").unwrap_or("");
            index += 1;
            if body.is_empty() {
                if index < tokens.len() && tokens[index].0 > item_indent {
                    let (value, next) = parse_yaml_tokens(tokens, index, tokens[index].0)?;
                    values.push(value);
                    index = next;
                } else {
                    values.push(Value::Null);
                }
            } else if let Some((key, raw_value)) = body.split_once(':') {
                let mut object = Map::new();
                let value = if raw_value.trim().is_empty()
                    && index < tokens.len()
                    && tokens[index].0 > item_indent
                {
                    let (value, next) = parse_yaml_tokens(tokens, index, tokens[index].0)?;
                    index = next;
                    value
                } else {
                    yaml_scalar(raw_value.trim(), line_number)?
                };
                object.insert(key.trim().into(), value);
                if index < tokens.len() && tokens[index].0 > item_indent {
                    let continuation_line = tokens[index].2;
                    let (continuation, next) = parse_yaml_tokens(tokens, index, tokens[index].0)?;
                    merge_object(
                        &mut object,
                        continuation.as_object().ok_or_else(|| {
                            format!("list mapping continuation invalid at line {continuation_line}")
                        })?,
                    )?;
                    index = next;
                }
                values.push(Value::Object(object));
            } else {
                values.push(yaml_scalar(body, line_number)?);
            }
        }
        Ok((Value::Array(values), index))
    } else {
        let mut object = Map::new();
        let mut index = start;
        while index < tokens.len() && tokens[index].0 == indent {
            let (_, item, line_number) = tokens[index];
            let Some((key, raw_value)) = item.split_once(':') else {
                return Err(format!("expected mapping at line {line_number}"));
            };
            let key = key.trim();
            if key.is_empty() {
                return Err(format!("empty YAML key at line {line_number}"));
            }
            index += 1;
            let value = if raw_value.trim().is_empty() {
                if index < tokens.len() && tokens[index].0 > indent {
                    let (nested, next) = parse_yaml_tokens(tokens, index, tokens[index].0)?;
                    index = next;
                    nested
                } else {
                    Value::Null
                }
            } else {
                yaml_scalar(raw_value.trim(), line_number)?
            };
            if object.insert(key.into(), value).is_some() {
                return Err(format!("duplicate YAML key {key:?} at line {line_number}"));
            }
        }
        Ok((Value::Object(object), index))
    }
}

fn merge_object(
    target: &mut Map<String, Value>,
    source: &Map<String, Value>,
) -> Result<(), String> {
    for (key, value) in source {
        if target.insert(key.clone(), value.clone()).is_some() {
            return Err(format!("duplicate YAML key {key:?}"));
        }
    }
    Ok(())
}

fn yaml_scalar(value: &str, line_number: usize) -> Result<Value, String> {
    let value = value
        .split_once(" #")
        .map_or(value, |(before, _)| before)
        .trim();
    if value == "null" || value == "~" {
        return Ok(Value::Null);
    }
    if matches!(value, "true" | "True" | "TRUE") {
        return Ok(Value::Bool(true));
    }
    if matches!(value, "false" | "False" | "FALSE") {
        return Ok(Value::Bool(false));
    }
    if let Some(value) = value
        .strip_prefix('"')
        .and_then(|text| text.strip_suffix('"'))
        .or_else(|| {
            value
                .strip_prefix('\'')
                .and_then(|text| text.strip_suffix('\''))
        })
    {
        return Ok(Value::String(value.into()));
    }
    if let Ok(number) = value.parse::<i64>() {
        return Ok(Value::Number(number.into()));
    }
    if let Ok(number) = value.parse::<u64>() {
        return Ok(Value::Number(number.into()));
    }
    if let Ok(number) = value.parse::<f64>() {
        let number = serde_json::Number::from_f64(number)
            .ok_or_else(|| format!("invalid number at line {line_number}"))?;
        return Ok(Value::Number(number));
    }
    if value.starts_with('[') && value.ends_with(']') {
        let body = &value[1..value.len() - 1];
        if body.trim().is_empty() {
            return Ok(Value::Array(Vec::new()));
        }
        return split_inline(body)
            .into_iter()
            .map(|item| yaml_scalar(item, line_number))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array);
    }
    if value.starts_with('{') && value.ends_with('}') {
        let body = &value[1..value.len() - 1];
        let mut object = Map::new();
        if body.trim().is_empty() {
            return Ok(Value::Object(object));
        }
        for entry in split_inline(body) {
            let Some((key, item)) = entry.split_once(':') else {
                return Err(format!("invalid inline mapping at line {line_number}"));
            };
            let key = yaml_scalar(key.trim(), line_number)?;
            let key = key.as_str().ok_or_else(|| {
                format!("inline mapping key must be a string at line {line_number}")
            })?;
            object.insert(key.into(), yaml_scalar(item.trim(), line_number)?);
        }
        return Ok(Value::Object(object));
    }
    if value.starts_with('[') || value.starts_with('{') {
        return Err(format!(
            "inline YAML collections are unsupported at line {line_number}"
        ));
    }
    Ok(Value::String(value.into()))
}

fn split_inline(input: &str) -> Vec<&str> {
    let mut entries = Vec::new();
    let mut start = 0;
    let mut depth = 0;
    let mut quote = None;
    let mut escaped = false;
    for (index, character) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if character == '\\' && quote == Some('"') {
            escaped = true;
            continue;
        }
        if matches!(character, '\'' | '"') {
            if quote == Some(character) {
                quote = None;
            } else if quote.is_none() {
                quote = Some(character);
            }
            continue;
        }
        if quote.is_none() {
            if matches!(character, '[' | '{') {
                depth += 1;
            } else if matches!(character, ']' | '}') {
                depth -= 1;
            } else if character == ',' && depth == 0 {
                entries.push(input[start..index].trim());
                start = index + 1;
            }
        }
    }
    entries.push(input[start..].trim());
    entries
}

fn ensure_allowed(object: &Map<String, Value>, allowed: &[&str], path: &str) -> Result<(), String> {
    if let Some(unknown) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("unknown field {path}.{unknown}"));
    }
    Ok(())
}

fn yaml_object<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{path} must be a mapping"))
}

fn yaml_u64(value: &Value, path: &str) -> Result<u64, String> {
    value
        .as_u64()
        .ok_or_else(|| format!("{path} must be a non-negative integer"))
}

fn yaml_usize(value: &Value, path: &str) -> Result<usize, String> {
    let value = yaml_u64(value, path)?;
    usize::try_from(value).map_err(|_| format!("{path} is too large"))
}

fn yaml_f64(value: &Value, path: &str) -> Result<f64, String> {
    value
        .as_f64()
        .ok_or_else(|| format!("{path} must be a number"))
}

fn yaml_string_list(value: &Value, path: &str) -> Result<Vec<String>, String> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    value
        .as_array()
        .ok_or_else(|| format!("{path} must be a list"))?
        .iter()
        .map(|item| {
            item.as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| format!("{path} entries must be strings"))
        })
        .collect()
}

fn set_u8(
    target: &mut u8,
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<(), String> {
    if let Some(value) = object.get(key) {
        if value.is_f64()
            && value
                .as_f64()
                .is_some_and(|number| (0.0..=1.0).contains(&number))
        {
            let number = value.as_f64().expect("checked");
            *target = (number * 100.0).round() as u8;
        } else {
            *target = u8::try_from(yaml_u64(value, &format!("{path}.{key}"))?)
                .map_err(|_| format!("{path}.{key} must be <= 255"))?;
        }
    }
    Ok(())
}

fn set_u64(
    target: &mut u64,
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<(), String> {
    if let Some(value) = object.get(key) {
        *target = yaml_u64(value, &format!("{path}.{key}"))?;
    }
    Ok(())
}

fn set_usize(
    target: &mut usize,
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<(), String> {
    if let Some(value) = object.get(key) {
        *target = yaml_usize(value, &format!("{path}.{key}"))?;
    }
    Ok(())
}

fn set_f64(
    target: &mut f64,
    object: &Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<(), String> {
    if let Some(value) = object.get(key) {
        *target = yaml_f64(value, &format!("{path}.{key}"))?;
    }
    Ok(())
}

pub fn export_dag_yml(runs: &[Run]) -> Result<String, String> {
    let mut document = String::from("version: 1\nruns:\n");
    for run in runs {
        document.push_str(&format!(
            "  - id: \"{}\"\n    nodes:\n",
            yaml_quote(&run.id)
        ));
        for step in &run.steps {
            document.push_str(&format!(
                "      - name: \"{}\"\n        tool: \"{}\"\n",
                yaml_quote(&step.name),
                yaml_quote(&step.tool)
            ));
            if let Some(parent) = &step.parent {
                document.push_str(&format!("        parent: \"{}\"\n", yaml_quote(parent)));
            }
        }
    }
    Ok(document)
}

fn yaml_quote(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn pretty(value: &impl serde::Serialize) -> Result<String, String> {
    serde_json::to_string_pretty(value).map_err(|error| error.to_string())
}

pub fn benchmark_case(index: usize) -> Run {
    use crate::model::{RunMetrics, Step};
    Run {
        id: format!("fixture-{index:04}"),
        timestamp: format!("{}", 2_000_000_000_u64.saturating_sub(index as u64)),
        kind: "fixture".into(),
        status: "ok".into(),
        intent: None,
        edge: false,
        user_input: Value::Null,
        steps: vec![Step {
            name: "lookup".into(),
            tool: "pinned_lookup".into(),
            principal: "test-principal".into(),
            output: Value::String("pinned payload".into()),
            expected_schema: Value::String("string".into()),
            expected_grounding: vec!["pinned".into()],
            expected_principals: vec!["test-principal".into()],
            sequence: 0,
            ..Step::default()
        }],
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_reference_yaml_and_preserves_section_values() {
        let config = parse_simple_yaml(
            r#"
window:
  rolling_days: 30
stratification:
  happy_paths: 40
  failures_and_corrections: 40
  edge_cases: 20
ingestion:
  format: otlp
  redaction:
    inline: true
assertions:
  - dag_order
  - grounding
graduation:
  min_30d_runs: 500
  min_pass_rate: 0.98
  max_sequence_variance: 0.05
"#,
        )
        .unwrap();
        assert_eq!(config.retention_days, 30);
        assert_eq!(config.strata.happy_paths, 40);
        assert_eq!(config.strata.failures_and_corrections, 40);
        assert_eq!(config.strata.edge_cases, 20);
        assert_eq!(config.ingestion["format"], "otlp");
        assert_eq!(config.assertions[1], "grounding");
        assert_eq!(config.graduation.minimum_runs, 500);
        assert_eq!(config.graduation.minimum_pass_rate, 0.98);
        assert_eq!(config.graduation.max_sequence_variance, 0.05);
    }

    #[test]
    fn parses_legacy_flat_aliases() {
        let config = parse_simple_yaml(
            r#"
retention_days: 15
strata:
  known: 20
  failures: 40
  drift: 40
graduation:
  minimum_runs: 12
"#,
        )
        .unwrap();
        assert_eq!(config.retention_days, 15);
        assert_eq!(config.strata.happy_paths, 20);
        assert_eq!(config.strata.failures_and_corrections, 40);
        assert_eq!(config.strata.edge_cases, 40);
        assert_eq!(config.graduation.minimum_runs, 12);
    }

    #[test]
    fn rejects_unknown_reference_fields() {
        let error = parse_simple_yaml(
            r#"
window:
  rolling_days: 30
  rolling_dayz: 30
"#,
        )
        .unwrap_err();
        assert!(error.contains("unknown field window.rolling_dayz"));
    }

    #[test]
    fn rejects_malformed_assertions_and_out_of_range_rates() {
        assert!(
            parse_simple_yaml("assertions:\n  - {name: A1}\n")
                .unwrap_err()
                .contains("assertions entries")
        );
        assert!(
            parse_simple_yaml("graduation:\n  min_pass_rate: 1.1\n")
                .unwrap_err()
                .contains("between zero and one")
        );
    }
}
