use agent_golden_eval::model::Config;
use agent_golden_eval::{
    bundle, evaluate_all, evaluate_all_with_judge, export_dag_yml, http, ingest, load_config, store,
};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), String> {
    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".into());
    let command_args = args.collect::<Vec<_>>();
    if command_args.len() == 1 && matches!(command_args[0].as_str(), "--help" | "-h") {
        print_help();
        return Ok(());
    }
    validate_command_args(&command, &command_args)?;
    match command.as_str() {
        "ingest" => ingest_command(&command_args),
        "init" => init_command(&command_args),
        "serve" => serve_command(&command_args),
        "health" => health_command(&command_args),
        "evaluate" => evaluate_command(&command_args),
        "cluster" => cluster_command(&command_args),
        "bundle" => bundle_command(&command_args),
        "graduate" => graduate_command(&command_args),
        "purge" => purge_command(&command_args),
        "snapshot" => snapshot_command(&command_args),
        "daily" => daily_command(&command_args),
        "export-dag" => export_dag_command(&command_args),
        "benchmark" => benchmark_command(&command_args),
        "help" | "--help" | "-h" => {
            print_help();
            Ok(())
        }
        _ => Err(format!("unknown command {command:?}; use --help")),
    }
}

fn validate_command_args(command: &str, args: &[String]) -> Result<(), String> {
    let allowed: &[&str] = match command {
        "ingest" => &["--input", "--store", "--kit"],
        "init" => &[
            "--agent-id",
            "--service-name",
            "--endpoint",
            "--store",
            "--out",
        ],
        "serve" => &["--addr", "--store", "--kit"],
        "health" => &["--url"],
        "evaluate" => &["--store", "--kit", "--judge-command", "--out"],
        "cluster" => &["--store", "--kit", "--min-volume", "--drop-bps", "--out"],
        "bundle" | "graduate" | "daily" | "export-dag" => &["--store", "--kit", "--out"],
        "purge" => &["--store", "--before-days"],
        "snapshot" => &["--store", "--kit"],
        "benchmark" => &["--cases"],
        "help" | "--help" | "-h" => &[],
        _ => return Ok(()),
    };
    let mut index = 0;
    let mut seen = std::collections::BTreeSet::new();
    while index < args.len() {
        let flag = args[index].as_str();
        if !allowed.contains(&flag) {
            return Err(format!("unknown argument {flag:?} for command {command:?}"));
        }
        if !seen.insert(flag) {
            return Err(format!("argument {flag:?} specified more than once"));
        }
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("missing value for argument {flag}"))?;
        if value.starts_with("--") {
            return Err(format!("missing value for argument {flag}"));
        }
        index += 2;
    }
    Ok(())
}

fn ingest_command(args: &[String]) -> Result<(), String> {
    let input = required(args, "--input")?;
    let store_path = option(args, "--store").unwrap_or_else(|| PathBuf::from(".golden-store"));
    let config = load_config(option(args, "--kit").as_deref())?;
    let raw = fs::read(input).map_err(|error| error.to_string())?;
    let runs = ingest::parse_input(&raw)?;
    store::purge(&store_path, config.retention_days)?;
    let added = store::append(&store_path, &runs)?;
    store::enforce_cap(&store_path, &config)?;
    println!("ingested {} run(s)", added);
    Ok(())
}

fn init_command(args: &[String]) -> Result<(), String> {
    let output = option(args, "--out").unwrap_or_else(|| PathBuf::from("eval-kit.yaml"));
    let agent_id = option_string(args, "--agent-id")
        .or_else(|| std::env::var("OTEL_SERVICE_NAME").ok())
        .unwrap_or_else(|| "my-agent".into());
    let service_name = option_string(args, "--service-name").unwrap_or_else(|| agent_id.clone());
    let endpoint = option_string(args, "--endpoint")
        .or_else(|| std::env::var("OTEL_EXPORTER_OTLP_TRACES_ENDPOINT").ok())
        .or_else(|| {
            std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
                .ok()
                .map(|endpoint| format!("{}/v1/traces", endpoint.trim_end_matches('/')))
        })
        .unwrap_or_else(|| "http://127.0.0.1:4318/v1/traces".into());
    let store = option_string(args, "--store")
        .or_else(|| std::env::var("AGENT_GOLDEN_EVAL_STORE").ok())
        .unwrap_or_else(|| ".golden-store".into());
    let result = agent_golden_eval::init::write(
        &output,
        &agent_golden_eval::init::InitOptions {
            agent_id: &agent_id,
            endpoint: &endpoint,
            service_name: &service_name,
            store: &store,
        },
    )?;
    println!("{}", agent_golden_eval::pretty(&result)?);
    Ok(())
}

fn serve_command(args: &[String]) -> Result<(), String> {
    let address = option_string(args, "--addr")
        .or_else(|| std::env::var("AGENT_GOLDEN_EVAL_ADDR").ok())
        .unwrap_or_else(|| "127.0.0.1:4318".into());
    let store_path = option(args, "--store")
        .or_else(|| {
            std::env::var("AGENT_GOLDEN_EVAL_STORE")
                .ok()
                .map(PathBuf::from)
        })
        .unwrap_or_else(|| PathBuf::from(".golden-store"));
    let kit = option(args, "--kit").or_else(|| {
        std::env::var("AGENT_GOLDEN_EVAL_KIT")
            .ok()
            .map(PathBuf::from)
    });
    let config = load_config(kit.as_deref())?;
    http::serve_with_config(&address, &store_path, &config)
}

fn health_command(args: &[String]) -> Result<(), String> {
    let url = option_string(args, "--url")
        .or_else(|| std::env::var("AGENT_GOLDEN_EVAL_HEALTH_URL").ok())
        .or_else(|| {
            std::env::var("AGENT_GOLDEN_EVAL_ADDR")
                .ok()
                .map(|address| format!("http://{}/health", address.trim_start_matches("http://")))
        })
        .unwrap_or_else(|| "http://127.0.0.1:4318/health".into());
    println!("{}", agent_golden_eval::pretty(&http::check_health(&url)?)?);
    Ok(())
}

fn evaluate_command(args: &[String]) -> Result<(), String> {
    let (runs, config) = load_runs_and_config(args)?;
    let store = option(args, "--store").unwrap_or_else(|| PathBuf::from(".golden-store"));
    let judge = option(args, "--judge-command")
        .map(|command| agent_golden_eval::eval::CommandTier2Judge { command });
    let evaluations = evaluate_with_daily_budget(
        &store,
        &runs,
        &config,
        judge
            .as_ref()
            .map(|judge| judge as &dyn agent_golden_eval::eval::Tier2Judge),
    )?;
    let output = agent_golden_eval::pretty(&evaluations)?;
    write_output(args, &output)?;
    Ok(())
}

fn cluster_command(args: &[String]) -> Result<(), String> {
    let (runs, config) = load_runs_and_config(args)?;
    let evaluations = evaluate_all(&runs, &config);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    let volume = option_string(args, "--min-volume")
        .map(|value| value.parse::<usize>().map_err(|error| error.to_string()))
        .transpose()?
        .unwrap_or(15);
    let drop = option_string(args, "--drop-bps")
        .map(|value| value.parse::<u64>().map_err(|error| error.to_string()))
        .transpose()?
        .unwrap_or(300);
    if drop > 10_000 {
        return Err("drop-bps must be <=10000".into());
    }
    write_output(
        args,
        &agent_golden_eval::pretty(&agent_golden_eval::cluster::summary(
            &runs,
            &evaluations,
            now,
            volume,
            drop as f64 / 10_000.0,
        ))?,
    )
}

fn evaluate_with_daily_budget(
    store: &std::path::Path,
    runs: &[agent_golden_eval::model::Run],
    config: &Config,
    judge: Option<&dyn agent_golden_eval::eval::Tier2Judge>,
) -> Result<Vec<agent_golden_eval::model::Evaluation>, String> {
    fs::create_dir_all(store).map_err(|error| error.to_string())?;
    let day = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs()
        / 86_400;
    let lock = store.join(format!("tier2-{day}.lock"));
    fs::create_dir(&lock).map_err(|error| format!("tier-2 budget lock unavailable: {error}"))?;
    struct BudgetLock(std::path::PathBuf);
    impl Drop for BudgetLock {
        fn drop(&mut self) {
            let _ = fs::remove_dir(&self.0);
        }
    }
    let _lock = BudgetLock(lock);
    let path = store.join(format!("tier2-{day}.json"));
    (|| {
        let used: usize = if path.exists() {
            serde_json::from_str(&fs::read_to_string(&path).map_err(|error| error.to_string())?)
                .map_err(|error| error.to_string())?
        } else {
            0
        };
        let mut remaining = config.clone();
        remaining.tier2_budget = config.tier2_budget.saturating_sub(used);
        let evaluations = evaluate_all_with_judge(runs, &remaining, judge);
        let added = evaluations
            .iter()
            .filter(|evaluation| evaluation.tier2_used)
            .count();
        fs::write(
            &path,
            serde_json::to_vec(&(used + added)).map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        Ok(evaluations)
    })()
}

fn bundle_command(args: &[String]) -> Result<(), String> {
    let (runs, config) = load_runs_and_config(args)?;
    let evaluations = evaluate_all(&runs, &config);
    write_output(
        args,
        &agent_golden_eval::pretty(&bundle::build(&runs, &evaluations))?,
    )
}

fn graduate_command(args: &[String]) -> Result<(), String> {
    let (runs, config) = load_runs_and_config(args)?;
    let evaluations = evaluate_all(&runs, &config);
    write_output(
        args,
        &agent_golden_eval::pretty(&bundle::graduation(&runs, &evaluations, &config))?,
    )
}

fn purge_command(args: &[String]) -> Result<(), String> {
    let store_path = option(args, "--store").unwrap_or_else(|| PathBuf::from(".golden-store"));
    let days = option_string(args, "--before-days")
        .map(|value| value.parse::<u64>().map_err(|error| error.to_string()))
        .transpose()?
        .or(Some(30));
    let removed = store::purge(&store_path, days.expect("default supplied"))?;
    println!("purged {removed} run(s)");
    Ok(())
}

fn snapshot_command(args: &[String]) -> Result<(), String> {
    let store_path = option(args, "--store").unwrap_or_else(|| PathBuf::from(".golden-store"));
    let config = load_config(option(args, "--kit").as_deref())?;
    store::purge(&store_path, config.retention_days)?;
    let path = store::snapshot(&store_path)?;
    println!("{}", path.display());
    Ok(())
}

fn daily_command(args: &[String]) -> Result<(), String> {
    let (runs, config) = load_runs_and_config(args)?;
    let store = option(args, "--store").unwrap_or_else(|| PathBuf::from(".golden-store"));
    let snapshot = match store::snapshot(&store) {
        Ok(path) => Some(path.display().to_string()),
        Err(error) if error.contains("immutable snapshot already exists") => None,
        Err(error) => return Err(error),
    };
    let evaluations = evaluate_all(&runs, &config);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    let clusters = agent_golden_eval::cluster::summary(&runs, &evaluations, now, 15, 0.03);
    let graduation = bundle::graduation(&runs, &evaluations, &config);
    write_output(
        args,
        &agent_golden_eval::pretty(
            &serde_json::json!({"snapshot":snapshot,"clusters":clusters,"graduation":graduation,"production_signals":agent_golden_eval::signals::daily_summary(&runs)}),
        )?,
    )
}

fn export_dag_command(args: &[String]) -> Result<(), String> {
    let (runs, _) = load_runs_and_config(args)?;
    write_output(args, &export_dag_yml(&runs)?)
}

fn benchmark_command(args: &[String]) -> Result<(), String> {
    let cases = option_string(args, "--cases")
        .map(|value| value.parse::<usize>().map_err(|error| error.to_string()))
        .transpose()?
        .unwrap_or(500);
    let runs = (0..cases)
        .map(agent_golden_eval::benchmark_case)
        .collect::<Vec<_>>();
    let started = Instant::now();
    let evaluations = evaluate_all(&runs, &Config::default());
    let seconds = started.elapsed().as_secs_f64();
    if cases >= 500 && seconds > 30.0 {
        return Err(format!(
            "benchmark exceeded 30s: {seconds:.3}s for {cases} cases"
        ));
    }
    println!(
        "{{\"cases\":{},\"seconds\":{:.6},\"passed\":{}}}",
        cases,
        seconds,
        evaluations.iter().filter(|result| result.pass).count()
    );
    Ok(())
}

fn load_runs_and_config(
    args: &[String],
) -> Result<(Vec<agent_golden_eval::model::Run>, Config), String> {
    let store_path = option(args, "--store").unwrap_or_else(|| PathBuf::from(".golden-store"));
    let config = load_config(option(args, "--kit").as_deref())?;
    store::purge(&store_path, config.retention_days)?;
    store::enforce_cap(&store_path, &config)?;
    let runs = store::load(&store_path)?;
    Ok((runs, config))
}

fn option(args: &[String], name: &str) -> Option<PathBuf> {
    option_string(args, name).map(PathBuf::from)
}

fn option_string(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].clone())
}

fn required(args: &[String], name: &str) -> Result<PathBuf, String> {
    option(args, name).ok_or_else(|| format!("missing required argument {name}"))
}

fn write_output(args: &[String], output: &str) -> Result<(), String> {
    if let Some(path) = option(args, "--out") {
        fs::write(path, output).map_err(|error| error.to_string())
    } else {
        println!("{output}");
        Ok(())
    }
}

fn print_help() {
    println!(
        "agent-golden-eval

Commands:
  init [--agent-id NAME] [--service-name NAME] [--endpoint URL] [--store DIR] [--out FILE]
  ingest --input FILE [--store DIR] [--kit FILE]
  serve [--addr HOST:PORT] [--store DIR] [--kit FILE]
  health [--url http://HOST:PORT/health]
  evaluate [--store DIR] [--kit FILE] [--judge-command FILE] [--out FILE]
  cluster [--store DIR] [--kit FILE] [--min-volume 15] [--drop-bps 300]
  bundle [--store DIR] [--kit FILE] [--out FILE]
  graduate [--store DIR] [--kit FILE] [--out FILE]
  purge [--store DIR] [--before-days 30]
  snapshot [--store DIR]
  daily [--store DIR] [--kit FILE] [--out FILE]
  export-dag [--store DIR] [--kit FILE] [--out FILE]
  benchmark [--cases 500]"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_tier_two_budget_persists_across_evaluations() {
        let path = std::env::temp_dir().join(format!("golden-budget-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        let config = Config {
            tier2_budget: 1,
            ..Config::default()
        };
        let mut run = agent_golden_eval::benchmark_case(1);
        run.steps[0].http_status = Some(500);
        let first =
            evaluate_with_daily_budget(&path, &[run.clone(), run.clone()], &config, None).unwrap();
        assert_eq!(first.iter().filter(|item| item.tier2_used).count(), 1);
        let second = evaluate_with_daily_budget(&path, &[run], &config, None).unwrap();
        assert!(!second[0].tier2_used);
        let _ = fs::remove_dir_all(path);
    }

    #[test]
    fn cli_validation_rejects_unknown_missing_and_duplicate_options() {
        let strings = |values: &[&str]| {
            values
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>()
        };
        assert!(validate_command_args("evaluate", &strings(&["--unknown", "x"])).is_err());
        assert!(validate_command_args("health", &strings(&["--url"])).is_err());
        assert!(validate_command_args("health", &strings(&["--url", "a", "--url", "b"])).is_err());
        assert!(validate_command_args("health", &strings(&["--url", "a"])).is_ok());
    }
}
