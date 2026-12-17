use crate::model::{Correction, ProductionSignal, Run, RunMetrics, Step};
use crate::redact::{redact_identifier, redact_value};
use serde_json::{Value, json};
use std::collections::BTreeMap;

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
        if crate::store::run_unix_seconds(&run.timestamp).is_none() {
            return Err(format!("run {:?} has an invalid timestamp", run.id));
        }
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
    redact_value(&mut run.user_input);
    redact_value(&mut run.attributes);
    redact_value(&mut run.expected);
    redact_value(&mut run.actual);
    for step in &mut run.steps {
        redact_identifier(&mut step.principal);
        for principal in &mut step.expected_principals {
            redact_identifier(principal);
        }
        redact_value(&mut step.input);
        redact_value(&mut step.input_schema);
        redact_value(&mut step.output);
        redact_value(&mut step.expected_schema);
        for grounding in &mut step.expected_grounding {
            redact_identifier(grounding);
        }
    }
    for correction in &mut run.corrections {
        redact_inline_text(&mut correction.message);
        redact_value(&mut correction.expected);
        redact_value(&mut correction.actual);
    }
    for signal in &mut run.signals {
        redact_value(&mut signal.evidence);
    }
}

fn redact_inline_text(text: &mut String) {
    let mut value = Value::String(text.clone());
    redact_value(&mut value);
    if let Value::String(redacted) = value {
        *text = redacted;
    }
}

fn otlp_runs(value: &Value) -> Result<Vec<Run>, String> {
    let mut runs = BTreeMap::<String, Run>::new();
    let mut prompts = BTreeMap::<String, Vec<PromptMarker>>::new();
    let resources = value["resourceSpans"]
        .as_array()
        .ok_or("resourceSpans must be an array")?;
    for resource in resources {
        let resource_attributes = resource
            .get("resource")
            .and_then(|value| value.get("attributes"))
            .map_or(Value::Null, |value| attributes(Some(value)));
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
                let parsed = otel_span(span, &resource_attributes)?;
                prompts
                    .entry(parsed.run.id.clone())
                    .or_default()
                    .extend(parsed.prompts);
                let parsed = parsed.run;
                let trace = runs.entry(parsed.id.clone()).or_insert_with(|| Run {
                    steps: Vec::new(),
                    corrections: Vec::new(),
                    signals: Vec::new(),
                    ..parsed.clone()
                });
                if trace.intent.is_none() {
                    trace.intent.clone_from(&parsed.intent);
                }
                if trace.user_input.is_null() && !parsed.user_input.is_null() {
                    trace.user_input.clone_from(&parsed.user_input);
                }
                if trace
                    .timestamp
                    .parse::<u64>()
                    .ok()
                    .zip(parsed.timestamp.parse::<u64>().ok())
                    .is_some_and(|(current, candidate)| candidate < current)
                {
                    trace.timestamp.clone_from(&parsed.timestamp);
                }
                trace.edge |= parsed.edge;
                trace.authorization_violations = trace
                    .authorization_violations
                    .saturating_add(parsed.authorization_violations);
                trace.steps.extend(parsed.steps);
                trace.corrections.extend(parsed.corrections);
                trace.signals.extend(parsed.signals);
                if parsed.status != "ok" && parsed.status != "unset" {
                    trace.status = parsed.status;
                }
            }
        }
    }
    for (trace_id, markers) in prompts {
        let Some(run) = runs.get_mut(&trace_id) else {
            continue;
        };
        add_reprompt_signals(run, markers);
    }
    for run in runs.values_mut() {
        run.steps.sort_by_key(|step| step.sequence);
        sort_signals(run);
    }
    Ok(runs.into_values().collect())
}

struct ParsedSpan {
    run: Run,
    prompts: Vec<PromptMarker>,
}

#[derive(Clone)]
struct PromptMarker {
    timestamp_ns: u64,
    timestamp: String,
    trace_id: String,
    span_id: String,
    source: String,
    evidence: Value,
}

fn otel_span(span: &Value, resource_attributes: &Value) -> Result<ParsedSpan, String> {
    let mut attributes = attributes(span.get("attributes"));
    if let Some(service_name) = resource_attributes.get("service.name") {
        attributes
            .as_object_mut()
            .expect("attributes returns an object")
            .insert("service.name".into(), service_name.clone());
    }
    let id = text(span, "traceId")
        .unwrap_or_else(|| text(span, "spanId").unwrap_or_else(|| "otel-run".into()));
    let span_id = text(span, "spanId").unwrap_or_default();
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
        .unwrap_or_else(|| "unset".into())
        .to_lowercase();
    let status = match status.as_str() {
        "1" | "ok" => "ok".into(),
        "2" | "error" => "error".into(),
        "unset" | "0" | "" => "unset".into(),
        _ => status,
    };
    let timestamp = scalar_text(span, "startTimeUnixNano").unwrap_or_default();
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
        principal: attr_string(&attributes, "enduser.id")
            .or_else(|| attr_string(&attributes, "user.id"))
            .unwrap_or_default(),
        input: attr_json(&attributes, "gen_ai.input.messages"),
        output: attr_json(&attributes, "gen_ai.output.messages"),
        expected_schema: attributes
            .get("eval.expected_schema")
            .cloned()
            .unwrap_or(Value::Null),
        sequence: attr_u64(&attributes, "eval.sequence").unwrap_or(0),
        latency_ms: duration_nanos / 1_000_000,
        retries: attr_u64(&attributes, "retry.count").unwrap_or(0),
        http_status: attr_u64(&attributes, "http.response.status_code")
            .and_then(|value| u16::try_from(value).ok()),
        aborted: status.contains("abort") || matches!(status.as_str(), "error" | "2"),
        tokens: attr_u64(&attributes, "gen_ai.usage.input_tokens")
            .unwrap_or(0)
            .saturating_add(attr_u64(&attributes, "gen_ai.usage.output_tokens").unwrap_or(0)),
        cost: attr_f64(&attributes, "gen_ai.usage.cost").unwrap_or(0.0),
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
    let mut signals = Vec::new();
    collect_attribute_signals(
        &attributes,
        &id,
        &span_id,
        &timestamp,
        "span.attribute",
        &mut signals,
    );
    if status == "error" {
        push_signal(
            &mut signals,
            signal(
                "error",
                &timestamp,
                &id,
                &span_id,
                "span.status",
                json!({"code": status}),
            ),
        );
    }
    if status.contains("abort") {
        push_signal(
            &mut signals,
            signal(
                "aborted",
                &timestamp,
                &id,
                &span_id,
                "span.status",
                json!({"code": status}),
            ),
        );
    }
    let mut prompts = Vec::new();
    collect_event_signals_and_prompts(span, &id, &span_id, &mut signals, &mut prompts);
    Ok(ParsedSpan {
        run: Run {
            id,
            timestamp,
            kind: "otlp".into(),
            status,
            intent: attr_string(&attributes, "gen_ai.agent.intent"),
            edge: attr_bool(&attributes, "eval.edge").unwrap_or(false),
            user_input: attr_json(&attributes, "gen_ai.input.messages"),
            steps: vec![step],
            corrections: correction,
            signals,
            attributes,
            expected: Value::Null,
            actual: Value::Null,
            metrics: RunMetrics::default(),
            authorization_violations: 0,
            canonical: false,
        },
        prompts,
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
        result.insert(key.into(), any_value(any).unwrap_or(Value::Null));
    }
    Value::Object(result)
}

fn any_value(value: &Value) -> Option<Value> {
    value
        .get("stringValue")
        .cloned()
        .or_else(|| {
            value.get("intValue").and_then(|item| {
                item.as_str()
                    .and_then(|text| text.parse::<i64>().ok())
                    .map(|number| Value::Number(number.into()))
                    .or_else(|| item.as_i64().map(|number| Value::Number(number.into())))
            })
        })
        .or_else(|| {
            value.get("doubleValue").and_then(|item| {
                item.as_f64()
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
            })
        })
        .or_else(|| value.get("boolValue").cloned())
        .or_else(|| value.get("bytesValue").cloned())
        .or_else(|| {
            value
                .get("arrayValue")
                .and_then(|item| item.get("values"))
                .and_then(Value::as_array)
                .map(|items| Value::Array(items.iter().filter_map(any_value).collect()))
        })
        .or_else(|| {
            value
                .get("kvlistValue")
                .and_then(|item| item.get("values"))
                .map(|values| attributes(Some(values)))
        })
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

fn scalar_text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(|item| {
        item.as_str()
            .map(ToOwned::to_owned)
            .or_else(|| item.as_u64().map(|number| number.to_string()))
    })
}

fn json_u64(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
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

fn attr_f64(attributes: &Value, key: &str) -> Option<f64> {
    attributes.get(key).and_then(Value::as_f64)
}

fn attr_bool(attributes: &Value, key: &str) -> Option<bool> {
    attributes.get(key).and_then(Value::as_bool).or_else(|| {
        attributes
            .get(key)
            .and_then(Value::as_str)
            .and_then(|value| value.parse().ok())
    })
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

fn collect_attribute_signals(
    values: &Value,
    trace_id: &str,
    span_id: &str,
    timestamp: &str,
    source: &str,
    signals: &mut Vec<ProductionSignal>,
) {
    let Some(object) = values.as_object() else {
        return;
    };
    for (key, value) in object {
        if let Some(kind) = signal_kind(key, value) {
            push_signal(
                signals,
                signal(
                    kind,
                    timestamp,
                    trace_id,
                    span_id,
                    source,
                    json!({"name": key, "value": value}),
                ),
            );
        }
        if matches!(
            key.as_str(),
            "http.response.status_code" | "http.status_code"
        ) && value
            .as_u64()
            .or_else(|| value.as_str()?.parse().ok())
            .is_some_and(|status| (400..=599).contains(&status))
        {
            push_signal(
                signals,
                signal(
                    "error",
                    timestamp,
                    trace_id,
                    span_id,
                    source,
                    json!({"name":key,"value":value}),
                ),
            );
        }
    }
}

fn collect_event_signals_and_prompts(
    span: &Value,
    trace_id: &str,
    span_id: &str,
    signals: &mut Vec<ProductionSignal>,
    prompts: &mut Vec<PromptMarker>,
) {
    for event in span
        .get("events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = text(event, "name").unwrap_or_default();
        let timestamp = scalar_text(event, "timeUnixNano")
            .or_else(|| scalar_text(span, "startTimeUnixNano"))
            .unwrap_or_default();
        let event_attributes = attributes(event.get("attributes"));
        let evidence = json!({"name": name, "attributes": event_attributes});
        if let Some(kind) = event_name_kind(&name) {
            push_signal(
                signals,
                signal(
                    kind,
                    &timestamp,
                    trace_id,
                    span_id,
                    "span.event",
                    evidence.clone(),
                ),
            );
        }
        if name.to_ascii_lowercase().contains("feedback")
            && event_attributes.get("value").is_some_and(negative_feedback)
        {
            push_signal(
                signals,
                signal(
                    "thumbs_down",
                    &timestamp,
                    trace_id,
                    span_id,
                    "span.event",
                    evidence.clone(),
                ),
            );
        }
        collect_attribute_signals(
            evidence
                .get("attributes")
                .expect("event evidence has attributes"),
            trace_id,
            span_id,
            &timestamp,
            "span.event.attribute",
            signals,
        );
        if is_prompt_event(&name) {
            prompts.push(PromptMarker {
                timestamp_ns: json_u64_str(&timestamp).unwrap_or(0),
                timestamp,
                trace_id: trace_id.into(),
                span_id: span_id.into(),
                source: format!("event:{name}"),
                evidence,
            });
        }
    }
}

fn signal(
    kind: &str,
    timestamp: &str,
    trace_id: &str,
    span_id: &str,
    source: &str,
    mut evidence: Value,
) -> ProductionSignal {
    redact_value(&mut evidence);
    ProductionSignal {
        kind: kind.into(),
        timestamp: timestamp.into(),
        trace_id: trace_id.into(),
        span_id: span_id.into(),
        source: source.into(),
        evidence,
    }
}

fn push_signal(signals: &mut Vec<ProductionSignal>, candidate: ProductionSignal) {
    if !signals.iter().any(|existing| {
        existing.kind == candidate.kind
            && existing.source == candidate.source
            && existing.span_id == candidate.span_id
            && existing.timestamp == candidate.timestamp
    }) {
        signals.push(candidate);
    }
}

fn signal_kind(key: &str, value: &Value) -> Option<&'static str> {
    let key = key.to_ascii_lowercase().replace(['-', '.'], "_");
    if (key.contains("thumbs_down") || key.contains("thumbs") || key.contains("feedback"))
        && !key.contains("positive")
        && !key.contains("thumbs_up")
        && (negative_feedback(value)
            || (key.contains("thumbs_down") && value.as_bool() == Some(true)))
    {
        return Some("thumbs_down");
    }
    if (key.contains("edit") || key.contains("correction") || key.contains("modified_response"))
        && truthy_or_content(value)
    {
        return Some("edit");
    }
    if (key.contains("hitl") || key.contains("human") || key.contains("approval"))
        && truthy_or_content(value)
        && (key.contains("reject") || value.as_str().is_some_and(matches_failure_word))
    {
        return Some("hitl_rejection");
    }
    if (key.contains("retry") || key.ends_with("_retries")) && positive_number(value) {
        return Some("retry");
    }
    let failed = value
        .as_str()
        .is_some_and(|text| matches_failure_word(text) && !text.is_empty())
        || value.as_bool() == Some(true);
    if (key.contains("step_limit") && truthy_or_content(value)) || (key.contains("limit") && failed)
    {
        return Some("step_limit");
    }
    if key.contains("abort") && failed {
        return Some("aborted");
    }
    if (key.contains("error") || key == "exception_type") && failed {
        return Some("error");
    }
    None
}

fn event_name_kind(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    if name.contains("thumbs_down") || name.contains("feedback.negative") {
        Some("thumbs_down")
    } else if name.contains("edit") || name.contains("correction") {
        Some("edit")
    } else if name.contains("hitl") && name.contains("reject")
        || name.contains("approval") && name.contains("reject")
    {
        Some("hitl_rejection")
    } else if name.contains("retry") {
        Some("retry")
    } else if name.contains("step_limit") {
        Some("step_limit")
    } else if name.contains("abort") || name.contains("cancel") {
        Some("aborted")
    } else if name.contains("error") || name.contains("exception") {
        Some("error")
    } else {
        None
    }
}

fn negative_feedback(value: &Value) -> bool {
    if let Some(number) = value.as_f64() {
        return number <= 2.0;
    }
    value.as_str().is_some_and(|text| {
        let text = text.to_ascii_lowercase();
        [
            "thumbs_down",
            "thumbs-down",
            "down",
            "negative",
            "dislike",
            "bad",
            "1",
            "2",
        ]
        .contains(&text.as_str())
    })
}

fn truthy_or_content(value: &Value) -> bool {
    !value.is_null()
        && value.as_bool() != Some(false)
        && value.as_f64() != Some(0.0)
        && !value.as_str().is_some_and(str::is_empty)
}

fn positive_number(value: &Value) -> bool {
    if value.as_f64().is_some_and(|number| number > 0.0) {
        true
    } else {
        value
            .as_str()
            .and_then(|text| text.parse::<f64>().ok())
            .is_some_and(|number| number > 0.0)
    }
}

fn matches_failure_word(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    [
        "reject",
        "rejected",
        "denied",
        "error",
        "failed",
        "abort",
        "aborted",
        "cancel",
        "cancelled",
        "timeout",
        "step_limit",
        "limit",
    ]
    .iter()
    .any(|word| text.contains(word))
}

fn is_prompt_event(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == "gen_ai.user.message"
        || name == "user.message"
        || name.contains("user_message")
        || name.contains("user_input")
        || name.contains("reprompt")
        || name.ends_with(".prompt")
}

fn add_reprompt_signals(run: &mut Run, mut markers: Vec<PromptMarker>) {
    markers.retain(|marker| marker.timestamp_ns > 0);
    markers.sort_by_key(|marker| marker.timestamp_ns);
    for pair in markers.windows(2) {
        let previous = &pair[0];
        let current = &pair[1];
        let elapsed = current.timestamp_ns.saturating_sub(previous.timestamp_ns);
        if elapsed > 0 && elapsed <= 60_000_000_000 {
            push_signal(
                &mut run.signals,
                signal(
                    "reprompt",
                    &current.timestamp,
                    &current.trace_id,
                    &current.span_id,
                    &current.source,
                    json!({
                        "elapsed_ms": elapsed / 1_000_000,
                        "prompt_event": current.evidence,
                    }),
                ),
            );
        }
    }
}

fn sort_signals(run: &mut Run) {
    run.signals.sort_by(|left, right| {
        left.timestamp
            .cmp(&right.timestamp)
            .then(left.kind.cmp(&right.kind))
            .then(left.source.cmp(&right.source))
    });
}

fn json_u64_str(value: &str) -> Option<u64> {
    value.parse().ok()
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

    #[test]
    fn normalizes_redacted_signal_attributes_and_events() {
        let input = json!({"resourceSpans":[{"resource":{"attributes":[
            {"key":"service.name","value":{"stringValue":"generic-agent"}}
        ]},"scopeSpans":[{"spans":[{
            "traceId":"trace-signals","spanId":"span-1","name":"turn",
            "startTimeUnixNano":"1000000000","endTimeUnixNano":"2000000000",
            "status":{"code":"ERROR"},
            "attributes":[
                {"key":"feedback.value","value":{"stringValue":"thumbs_down"}},
                {"key":"retry.count","value":{"intValue":"2"}},
                {"key":"hitl.approval","value":{"stringValue":"rejected"}},
                {"key":"execution.step_limit","value":{"boolValue":true}},
                {"key":"contact.email","value":{"stringValue":"person@example.com"}}
            ],
            "events":[
                {"name":"user.message","timeUnixNano":"3000000000","attributes":[]},
                {"name":"user.reprompt","timeUnixNano":"5000000000","attributes":[
                    {"key":"content","value":{"stringValue":"token=secret"}}
                ]},
                {"name":"response.edited","timeUnixNano":"6000000000","attributes":[]}
            ]
        }]}]}]});
        let runs = parse_value(&input).unwrap();
        let run = &runs[0];
        let kinds = run
            .signals
            .iter()
            .map(|signal| signal.kind.as_str())
            .collect::<Vec<_>>();
        assert!(kinds.contains(&"thumbs_down"));
        assert!(kinds.contains(&"retry"));
        assert!(kinds.contains(&"hitl_rejection"));
        assert!(kinds.contains(&"step_limit"));
        assert!(kinds.contains(&"error"));
        assert!(kinds.contains(&"edit"));
        assert!(kinds.contains(&"reprompt"), "signals: {kinds:?}");
        assert_eq!(run.attributes["service.name"], "generic-agent");
        let json = serde_json::to_string(&run.signals).unwrap();
        assert!(!json.contains("person@example.com"));
        assert!(!json.contains("token=secret"));
    }

    #[test]
    fn positive_feedback_is_not_negative_and_http_failures_are_signals() {
        let input = json!({"resourceSpans":[{"scopeSpans":[{"spans":[{
            "traceId":"trace-positive","spanId":"span-1","name":"turn",
            "startTimeUnixNano":1000000,"endTimeUnixNano":2000000,
            "attributes":[
                {"key":"feedback.positive","value":{"boolValue":true}},
                {"key":"http.response.status_code","value":{"intValue":"503"}}
            ]
        }]}]}]});
        let run = parse_value(&input).unwrap().remove(0);
        assert!(
            !run.signals
                .iter()
                .any(|signal| signal.kind == "thumbs_down")
        );
        assert!(run.signals.iter().any(|signal| signal.kind == "error"));
    }

    #[test]
    fn parses_otlp_any_values_numbers_and_sorted_steps() {
        let input = json!({"resourceSpans":[{"scopeSpans":[{"spans":[
            {
                "traceId":"trace-values","spanId":"later","name":"later",
                "startTimeUnixNano":2_000_000_000u64,"endTimeUnixNano":3_000_000_000u64,
                "attributes":[
                    {"key":"eval.sequence","value":{"intValue":"2"}},
                    {"key":"gen_ai.usage.input_tokens","value":{"intValue":"3"}},
                    {"key":"gen_ai.usage.output_tokens","value":{"intValue":"4"}},
                    {"key":"metadata","value":{"kvlistValue":{"values":[
                        {"key":"tags","value":{"arrayValue":{"values":[
                            {"stringValue":"a"}
                        ]}}}
                    ]}}}
                ]
            },
            {
                "traceId":"trace-values","spanId":"earlier","name":"earlier",
                "startTimeUnixNano":1000000000,"endTimeUnixNano":1500000000,
                "attributes":[{"key":"eval.sequence","value":{"intValue":"1"}}]
            }
        ]}]}]});
        let run = parse_value(&input).unwrap().remove(0);
        assert_eq!(run.steps[0].name, "earlier");
        assert_eq!(run.steps[1].tokens, 7);
        assert_eq!(run.attributes["metadata"]["tags"][0], "a");
    }

    #[test]
    fn rejects_invalid_native_timestamps_instead_of_purging_silently() {
        let error = parse_value(&json!({"id":"bad-time","timestamp":"not-a-time"})).unwrap_err();
        assert!(error.contains("invalid timestamp"));
    }
}
