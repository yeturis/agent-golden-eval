use crate::model::{Correction, Run, RunMetrics, Step};
use crate::redact::{redact_identifier, redact_value};
use serde_json::{Value, json};

pub fn parse_input(raw: &[u8]) -> Result<Vec<Run>, String> {
    let value: Value = serde_json::from_slice(raw).map_err(|error| error.to_string())?;
    parse_value(&value)
}

pub fn parse_value(value: &Value) -> Result<Vec<Run>, String> {
    let mut runs = if value.get("resourceSpans").is_some() {
        otlp_runs(value)?
    } else if let Some(array) = value.as_array() {
        array.iter().map(native_run).collect::<Result<_, _>>()?
    } else if value.get("runs").and_then(Value::as_array).is_some() {
        value["runs"]
            .as_array()
            .expect("checked array")
            .iter()
            .map(native_run)
            .collect::<Result<_, _>>()?
    } else {
        vec![native_run(value)?]
    };
    for run in &mut runs {
        redact_run(run);
    }
    Ok(runs)
}

fn native_run(value: &Value) -> Result<Run, String> {
    serde_json::from_value(value.clone()).map_err(|error| format!("invalid run: {error}"))
}

fn redact_run(run: &mut Run) {
    if run.timestamp.is_empty() {
        run.timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or_else(|_| "0".into(), |duration| duration.as_secs().to_string());
    }
    redact_value(&mut run.attributes);
    redact_value(&mut run.expected);
    redact_value(&mut run.actual);
    for step in &mut run.steps {
        redact_identifier(&mut step.principal);
        for principal in &mut step.expected_principals {
            redact_identifier(principal);
        }
        redact_value(&mut step.input);
        redact_value(&mut step.output);
    }
    for correction in &mut run.corrections {
        redact_value(&mut correction.expected);
        redact_value(&mut correction.actual);
    }
}

fn otlp_runs(value: &Value) -> Result<Vec<Run>, String> {
    let mut runs = std::collections::BTreeMap::<String, Run>::new();
    let resources = value["resourceSpans"]
        .as_array()
        .ok_or("resourceSpans must be an array")?;
    for resource in resources {
        for scope in resource
            .get("scopeSpans")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            for span in scope
                .get("spans")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let parsed = otel_span(span)?;
                let trace = runs.entry(parsed.id.clone()).or_insert_with(|| Run {
                    steps: Vec::new(),
                    corrections: Vec::new(),
                    ..parsed.clone()
                });
                trace.steps.extend(parsed.steps);
                trace.corrections.extend(parsed.corrections);
                if parsed.status != "ok" {
                    trace.status = parsed.status;
                }
            }
        }
    }
    Ok(runs.into_values().collect())
}

fn otel_span(span: &Value) -> Result<Run, String> {
    let attributes = attributes(span.get("attributes"));
    let id = text(span, "traceId")
        .unwrap_or_else(|| text(span, "spanId").unwrap_or_else(|| "otel-run".into()));
    let status = span
        .pointer("/status/code")
        .and_then(|value| {
            value
                .as_str()
                .map(ToOwned::to_owned)
                .or_else(|| value.as_u64().map(|code| code.to_string()))
        })
        .or_else(|| {
            span.pointer("/status/message")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| "ok".into())
        .to_lowercase();
    let duration_nanos = span
        .get("endTimeUnixNano")
        .and_then(json_u64)
        .unwrap_or(0)
        .saturating_sub(
            span.get("startTimeUnixNano")
                .and_then(json_u64)
                .unwrap_or(0),
        );
    let tool = attr_string(&attributes, "gen_ai.tool.name").unwrap_or_default();
    let step = Step {
        name: text(span, "name").unwrap_or_default(),
        tool,
        parent: text(span, "parentSpanId").filter(|value| !value.is_empty()),
        principal: attr_string(&attributes, "enduser.id").unwrap_or_default(),
        input: attr_json(&attributes, "gen_ai.input.messages"),
        output: attr_json(&attributes, "gen_ai.output.messages"),
        expected_schema: attributes
            .get("eval.expected_schema")
            .cloned()
            .unwrap_or(Value::Null),
        sequence: attr_u64(&attributes, "eval.sequence").unwrap_or(0),
        latency_ms: duration_nanos / 1_000_000,
        retries: attr_u64(&attributes, "retry.count").unwrap_or(0),
        http_status: attr_u64(&attributes, "http.response.status_code").map(|n| n as u16),
        aborted: status.contains("abort") || matches!(status.as_str(), "error" | "2"),
        ..Step::default()
    };
    let mut correction = Vec::new();
    if let Some(message) = attr_string(&attributes, "correction.message") {
        correction.push(Correction {
            message,
            expected: attributes
                .get("correction.expected")
                .cloned()
                .unwrap_or(Value::Null),
            actual: attributes
                .get("correction.actual")
                .cloned()
                .unwrap_or(Value::Null),
            approved: false,
        });
    }
    Ok(Run {
        id,
        timestamp: text(span, "startTimeUnixNano").unwrap_or_default(),
        kind: "otlp".into(),
        status,
        intent: attr_string(&attributes, "gen_ai.agent.intent"),
        edge: attr_string(&attributes, "eval.edge").is_some_and(|value| value == "true"),
        user_input: attr_json(&attributes, "gen_ai.input.messages"),
        steps: vec![step],
        corrections: correction,
        attributes,
        expected: Value::Null,
        actual: Value::Null,
        metrics: RunMetrics::default(),
        authorization_violations: 0,
        canonical: false,
    })
}

fn attributes(raw: Option<&Value>) -> Value {
    let mut result = serde_json::Map::new();
    for entry in raw.and_then(Value::as_array).into_iter().flatten() {
        let Some(key) = entry.get("key").and_then(Value::as_str) else {
            continue;
        };
        let Some(any) = entry.get("value") else {
            continue;
        };
        let value = any
            .get("stringValue")
            .cloned()
            .or_else(|| {
                any.get("intValue").and_then(|value| {
                    value
                        .as_str()
                        .and_then(|text| text.parse::<i64>().ok())
                        .map(|number| Value::Number(number.into()))
                        .or_else(|| value.as_i64().map(|number| Value::Number(number.into())))
                })
            })
            .or_else(|| {
                any.get("doubleValue").and_then(|value| {
                    value
                        .as_f64()
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                })
            })
            .or_else(|| any.get("boolValue").cloned())
            .unwrap_or_else(|| json!(any.to_string()));
        result.insert(key.into(), value);
    }
    Value::Object(result)
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

fn json_u64(value: &Value) -> Option<u64> {
    value.as_str()?.parse().ok()
}

fn attr_string(attributes: &Value, key: &str) -> Option<String> {
    attributes
        .get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

fn attr_u64(attributes: &Value, key: &str) -> Option<u64> {
    attributes.get(key).and_then(Value::as_u64)
}

fn attr_json(attributes: &Value, key: &str) -> Value {
    attributes
        .get(key)
        .cloned()
        .and_then(|value| {
            value
                .as_str()
                .and_then(|text| serde_json::from_str(text).ok())
                .or(Some(value))
        })
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_otlp_and_redacts_attributes() {
        let input = json!({"resourceSpans":[{"scopeSpans":[{"spans":[{
            "traceId":"trace-1","spanId":"span-1","name":"call",
            "startTimeUnixNano":"1000000","endTimeUnixNano":"2000000",
            "attributes":[
                {"key":"api.token","value":{"stringValue":"secret"}},
                {"key":"gen_ai.tool.name","value":{"stringValue":"lookup"}}
            ]
        }]}]}]});
        let runs = parse_value(&input).unwrap();
        assert_eq!(runs[0].id, "trace-1");
        assert_eq!(runs[0].steps[0].tool, "lookup");
        assert_eq!(runs[0].attributes["api.token"], "[REDACTED]");
    }
}
