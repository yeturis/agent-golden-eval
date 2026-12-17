use crate::eval;
use crate::model::{Config, Evaluation, Run};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn append(store: &Path, runs: &[Run]) -> Result<usize, String> {
    fs::create_dir_all(store).map_err(|error| error.to_string())?;
    let mut ids: std::collections::BTreeSet<_> =
        load(store)?.into_iter().map(|run| run.id).collect();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(store.join("runs.jsonl"))
        .map_err(|error| error.to_string())?;
    let mut added = 0;
    for run in runs {
        if !ids.insert(run.id.clone()) {
            continue;
        }
        let line = serde_json::to_string(run).map_err(|error| error.to_string())?;
        writeln!(file, "{line}").map_err(|error| error.to_string())?;
        added += 1;
    }
    Ok(added)
}

pub fn load(store: &Path) -> Result<Vec<Run>, String> {
    let path = store.join("runs.jsonl");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(|error| error.to_string()))
        .collect()
}

pub fn purge(store: &Path, days: u64) -> Result<usize, String> {
    let runs = load(store)?;
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs();
    let cutoff = seconds.saturating_sub(days.saturating_mul(86_400));
    let retained = runs
        .into_iter()
        .filter(|run| run_unix_seconds(&run.timestamp).is_some_and(|value| value >= cutoff))
        .collect::<Vec<_>>();
    let removed = rewrite(store, retained).map(|before_after| before_after.0 - before_after.1)?;
    let snapshots = store.join("snapshots");
    if snapshots.exists() {
        for entry in fs::read_dir(&snapshots).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let day = entry
                .path()
                .file_stem()
                .and_then(|value| value.to_str())
                .and_then(|value| value.parse::<u64>().ok());
            if day.is_some_and(|value| value.saturating_mul(86_400) < cutoff) {
                fs::remove_file(entry.path()).map_err(|error| error.to_string())?;
            }
        }
    }
    Ok(removed)
}

pub fn run_unix_seconds(timestamp: &str) -> Option<u64> {
    if let Ok(number) = timestamp.parse::<u128>() {
        let seconds = match number {
            100_000_000_000_000_000.. => number / 1_000_000_000,
            100_000_000_000_000.. => number / 1_000_000,
            100_000_000_000.. => number / 1_000,
            _ => number,
        };
        return u64::try_from(seconds).ok();
    }
    let timestamp = timestamp.strip_suffix('Z').unwrap_or(timestamp);
    let (date, time) = timestamp.split_once('T')?;
    let date = date.split('-').collect::<Vec<_>>();
    let time = time.split(':').collect::<Vec<_>>();
    if date.len() != 3 || time.len() != 3 {
        return None;
    }
    let year = date[0].parse::<i64>().ok()?;
    let month = date[1].parse::<u32>().ok()?;
    let day = date[2].parse::<u32>().ok()?;
    let hour = time[0].parse::<u64>().ok()?;
    let minute = time[1].parse::<u64>().ok()?;
    let (second, fraction) = time[2]
        .split_once('.')
        .map_or((time[2], None), |(seconds, fraction)| {
            (seconds, Some(fraction))
        });
    if fraction
        .is_some_and(|value| value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return None;
    }
    let second = second.parse::<u64>().ok()?;
    if year < 1970
        || !(1..=12).contains(&month)
        || day == 0
        || u64::from(day) > days_in_month(month, is_leap_year(year))
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days_before_year = (1970..year).map(days_in_year).sum::<u64>();
    let leap = is_leap_year(year);
    let days_before_month = (1..month)
        .map(|month| days_in_month(month, leap))
        .sum::<u64>();
    Some(
        (days_before_year + days_before_month + u64::from(day.saturating_sub(1))) * 86_400
            + hour * 3_600
            + minute * 60
            + second,
    )
}

fn days_in_year(year: i64) -> u64 {
    if is_leap_year(year) { 366 } else { 365 }
}

fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(month: u32, leap: bool) -> u64 {
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

pub fn enforce_cap(store: &Path, config: &Config) -> Result<usize, String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Class {
        HappyPath,
        FailureOrCorrection,
        EdgeCase,
    }

    let runs = load(store)?;
    if runs.len() <= config.cap {
        return Ok(runs.len());
    }
    let mut budget = 0;
    let evaluated = runs
        .iter()
        .map(|run| eval::evaluate(run, config, &runs, &mut budget))
        .collect::<Vec<_>>();
    let mut classes = [
        (
            Class::HappyPath,
            config.cap * usize::from(config.strata.happy_paths) / 100,
        ),
        (
            Class::FailureOrCorrection,
            config.cap * usize::from(config.strata.failures_and_corrections) / 100,
        ),
        (
            Class::EdgeCase,
            config.cap * usize::from(config.strata.edge_cases) / 100,
        ),
    ];
    let remainder = config.cap - classes.iter().map(|(_, quota)| quota).sum::<usize>();
    classes[0].1 += remainder;
    let mut selected = Vec::new();
    let mut chosen = vec![false; runs.len()];
    for (class, quota) in classes {
        for (index, evaluation) in evaluated.iter().enumerate().rev() {
            let matches = match class {
                Class::FailureOrCorrection => {
                    failure_or_correction_selector(&runs[index], evaluation)
                }
                Class::EdgeCase => edge_case_selector(&runs[index], evaluation),
                Class::HappyPath => happy_path_selector(&runs[index], evaluation),
            };
            if selected.len() >= config.cap || !matches || chosen[index] {
                continue;
            }
            if selected
                .iter()
                .filter(|(_, selected_class)| selected_class == &class)
                .count()
                >= quota
            {
                continue;
            }
            selected.push((runs[index].clone(), class));
            chosen[index] = true;
        }
    }
    let mut remaining = runs
        .iter()
        .cloned()
        .enumerate()
        .filter(|(index, _)| !chosen[*index])
        .map(|(_, run)| run)
        .rev();
    while selected.len() < config.cap {
        let Some(run) = remaining.next() else { break };
        selected.push((run, Class::HappyPath));
    }
    let selected_ids = selected
        .iter()
        .map(|(run, _)| run.id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let retained = runs
        .iter()
        .filter(|run| selected_ids.contains(run.id.as_str()))
        .cloned()
        .collect();
    rewrite(store, retained)?;
    Ok(config.cap)
}

fn failure_or_correction_selector(run: &Run, evaluation: &Evaluation) -> bool {
    !is_edge_case(run, evaluation) && (!evaluation.pass || !run.corrections.is_empty())
}

fn edge_case_selector(run: &Run, evaluation: &Evaluation) -> bool {
    is_edge_case(run, evaluation)
}

fn is_edge_case(run: &Run, evaluation: &Evaluation) -> bool {
    let kind = run.kind.to_ascii_lowercase();
    run.edge
        || run.authorization_violations > 0
        || evaluation.cluster == "drift"
        || kind.contains("edge")
        || kind.contains("adversarial")
        || kind.contains("auth")
}

fn happy_path_selector(run: &Run, evaluation: &Evaluation) -> bool {
    evaluation.pass && run.corrections.is_empty() && !edge_case_selector(run, evaluation)
}

fn rewrite(store: &Path, runs: Vec<Run>) -> Result<(usize, usize), String> {
    fs::create_dir_all(store).map_err(|error| error.to_string())?;
    let old = load(store)?.len();
    let path = store.join("runs.jsonl.new");
    let mut file = fs::File::create(&path).map_err(|error| error.to_string())?;
    for run in &runs {
        writeln!(
            file,
            "{}",
            serde_json::to_string(run).map_err(|error| error.to_string())?
        )
        .map_err(|error| error.to_string())?;
    }
    let destination = store.join("runs.jsonl");
    if destination.exists() {
        fs::remove_file(&destination).map_err(|error| error.to_string())?;
    }
    fs::rename(&path, destination).map_err(|error| error.to_string())?;
    Ok((old, runs.len()))
}

pub fn snapshot(store: &Path) -> Result<PathBuf, String> {
    let dir = store.join("snapshots");
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let day = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())?
        .as_secs()
        / 86_400;
    let path = dir.join(format!("{day}.json"));
    if path.exists() {
        return Err(format!(
            "immutable snapshot already exists: {}",
            path.display()
        ));
    }
    let source = load(store)?;
    let bytes = serde_json::to_vec_pretty(&source).map_err(|error| error.to_string())?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|error| error.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Correction, RunMetrics};
    use serde_json::Value;

    #[test]
    fn appends_and_loads_runs_without_mutation() {
        let root = std::env::current_dir()
            .unwrap()
            .join(format!("target-test-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let run = Run {
            id: "one".into(),
            timestamp: "1".into(),
            kind: "test".into(),
            status: "ok".into(),
            intent: None,
            edge: false,
            user_input: Value::Null,
            steps: vec![],
            corrections: vec![],
            signals: vec![],
            attributes: Value::Null,
            expected: Value::Null,
            actual: Value::Null,
            metrics: RunMetrics::default(),
            authorization_violations: 0,
            canonical: true,
        };
        append(&root, std::slice::from_ref(&run)).unwrap();
        assert_eq!(load(&root).unwrap()[0].id, "one");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cap_uses_happy_failure_and_edge_strata() {
        let root = std::env::current_dir()
            .unwrap()
            .join(format!("target-strata-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut runs = Vec::new();
        for category in ["happy", "failure", "edge"] {
            for index in 0..8 {
                let correction = (category == "failure").then(|| Correction {
                    message: "explicit correction".into(),
                    expected: Value::Null,
                    actual: Value::Null,
                    approved: false,
                });
                runs.push(Run {
                    id: format!("{category}-{index}"),
                    timestamp: "2000000000".into(),
                    kind: "test".into(),
                    status: "ok".into(),
                    intent: None,
                    edge: category == "edge",
                    user_input: Value::Null,
                    steps: Vec::new(),
                    corrections: correction.into_iter().collect(),
                    signals: Vec::new(),
                    attributes: Value::Null,
                    expected: Value::Null,
                    actual: Value::Null,
                    metrics: RunMetrics::default(),
                    authorization_violations: 0,
                    canonical: true,
                });
            }
        }
        append(&root, &runs).unwrap();
        let config = Config {
            cap: 10,
            ..Config::default()
        };
        assert_eq!(enforce_cap(&root, &config).unwrap(), 10);
        let retained = load(&root).unwrap();
        assert_eq!(
            retained
                .iter()
                .filter(|run| run.id.starts_with("happy-"))
                .count(),
            4
        );
        assert_eq!(
            retained
                .iter()
                .filter(|run| run.id.starts_with("failure-"))
                .count(),
            4
        );
        assert_eq!(
            retained
                .iter()
                .filter(|run| run.id.starts_with("edge-"))
                .count(),
            2
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn parses_common_unix_timestamp_units_and_validates_dates() {
        assert_eq!(run_unix_seconds("1700000000"), Some(1_700_000_000));
        assert_eq!(run_unix_seconds("1700000000123"), Some(1_700_000_000));
        assert_eq!(run_unix_seconds("1700000000123456"), Some(1_700_000_000));
        assert_eq!(run_unix_seconds("1700000000123456789"), Some(1_700_000_000));
        assert_eq!(
            run_unix_seconds("2024-02-29T23:59:59.123Z"),
            Some(1_709_251_199)
        );
        assert_eq!(run_unix_seconds("2023-02-29T00:00:00Z"), None);
        assert_eq!(run_unix_seconds("1969-12-31T23:59:59Z"), None);
        assert_eq!(run_unix_seconds("2024-01-01T24:00:00Z"), None);
    }
}
