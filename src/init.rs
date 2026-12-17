use serde_json::json;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct InitOptions<'a> {
    pub agent_id: &'a str,
    pub endpoint: &'a str,
    pub service_name: &'a str,
    pub store: &'a str,
}

pub fn render(options: &InitOptions<'_>) -> String {
    format!(
        "kit_version: \"1.0\"\nagent_id: {agent_id:?}\nwindow:\n  rolling_days: 30\n  max_golden_cases: 1000\nstratification:\n  happy_paths: 0.4\n  failures_and_corrections: 0.4\n  edge_cases: 0.2\ningestion:\n  source: otlp-json\n  format: otlp-json\n  traces_endpoint: {endpoint:?}\n  service_name: {service_name:?}\n  pii_redaction: true\n  implicit_failure_retry_seconds: 60\nassertions:\n  tier1_deterministic:\n    - A1\n    - A2\n    - A3\n    - A4\n    - A5\ngraduation:\n  min_30d_runs: 500\n  min_pass_rate: 0.98\n  max_sequence_variance: 0.05\n  output_format: dag-yaml\ntier2_budget: 100\n# OTEL_EXPORTER_OTLP_TRACES_ENDPOINT={endpoint}\n# OTEL_SERVICE_NAME={service_name}\n# AGENT_GOLDEN_EVAL_STORE={store}\n",
        agent_id = options.agent_id,
        endpoint = options.endpoint,
        service_name = options.service_name,
        store = options.store,
    )
}

pub fn write(path: &Path, options: &InitOptions<'_>) -> Result<serde_json::Value, String> {
    if path.exists() {
        return Err(format!("refusing to overwrite {}", path.display()));
    }
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    fs::write(path, render(options)).map_err(|error| error.to_string())?;
    Ok(json!({
        "kit": path,
        "agent_id": options.agent_id,
        "traces_endpoint": options.endpoint,
        "service_name": options.service_name,
        "store": options.store
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_generic_exporter_configuration() {
        let text = render(&InitOptions {
            agent_id: "my-agent",
            endpoint: "http://127.0.0.1:4318/v1/traces",
            service_name: "my-agent",
            store: ".golden-store",
        });
        assert!(text.contains("agent_id: \"my-agent\""));
        assert!(text.contains("# OTEL_EXPORTER_OTLP_TRACES_ENDPOINT=http://"));
        assert!(text.contains("pii_redaction: true"));
        let root: serde_json::Value = crate::parse_simple_yaml(&text).unwrap().ingestion;
        assert_eq!(root["traces_endpoint"], "http://127.0.0.1:4318/v1/traces");
        assert_eq!(root["service_name"], "my-agent");
    }
}
