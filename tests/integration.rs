use agent_golden_eval::{bundle, evaluate_all, export_dag_yml, ingest, load_config};
use std::path::Path;

#[test]
fn fixture_runs_pass_and_graduation_waits() {
    let raw = include_bytes!("../fixtures/valid-run.json");
    let runs = ingest::parse_input(raw).unwrap();
    let config = load_config(Some(Path::new("eval-kit.yaml"))).unwrap();
    assert_eq!(config.strata.happy_paths, 40);
    assert_eq!(config.strata.failures_and_corrections, 40);
    assert_eq!(config.strata.edge_cases, 20);
    assert_eq!(config.agent_id.as_deref(), Some("sales-order-rescue-agent"));
    let evaluations = evaluate_all(&runs, &config);
    assert!(evaluations[0].pass);
    assert_eq!(evaluations[0].assertions.len(), 5);
    let readiness = bundle::graduation(&runs, &evaluations, &config);
    assert_eq!(readiness["ready"], false);
    assert_eq!(readiness["human_approval_required"], true);
}

#[test]
fn correction_bundle_contains_failed_id_and_diff() {
    let raw = br#"{"id":"failed","status":"ok","steps":[{"name":"bad","http_status":500}]}"#;
    let runs = ingest::parse_input(raw).unwrap();
    let config = load_config(None).unwrap();
    let evaluations = evaluate_all(&runs, &config);
    let bundle = bundle::build(&runs, &evaluations);
    assert_eq!(bundle.failed_run_ids, vec!["failed"]);
    assert!(!bundle.diffs.is_empty());
    assert!(bundle.approval_required);
    assert!(!bundle.approved);
}

#[test]
fn otlp_fixture_and_dag_export_are_supported() {
    let raw = include_bytes!("../fixtures/otlp-run.json");
    let runs = ingest::parse_input(raw).unwrap();
    assert_eq!(runs[0].kind, "otlp");
    let yaml = export_dag_yml(&runs).unwrap();
    assert!(yaml.contains("fixture-otlp-trace"));
    assert!(yaml.contains("pinned_lookup"));
}

#[test]
fn benchmark_500_completes_within_thirty_seconds() {
    let cases = (0..500)
        .map(agent_golden_eval::benchmark_case)
        .collect::<Vec<_>>();
    let started = std::time::Instant::now();
    let evaluations = evaluate_all(&cases, &agent_golden_eval::model::Config::default());
    assert_eq!(evaluations.len(), 500);
    assert!(started.elapsed() <= std::time::Duration::from_secs(30));
}
