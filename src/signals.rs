use crate::model::Run;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize)]
pub struct SignalSummary {
    pub total: usize,
    pub runs_with_signals: usize,
    pub by_type: BTreeMap<String, usize>,
}

pub fn daily_summary(runs: &[Run]) -> SignalSummary {
    let mut by_type = BTreeMap::<String, usize>::new();
    let mut total = 0;
    let mut runs_with_signals = 0;
    for run in runs {
        if !run.signals.is_empty() {
            runs_with_signals += 1;
        }
        for signal in &run.signals {
            total += 1;
            *by_type.entry(signal.kind.clone()).or_default() += 1;
        }
    }
    SignalSummary {
        total,
        runs_with_signals,
        by_type,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ProductionSignal;

    #[test]
    fn summarizes_explicit_signal_types() {
        let mut run = crate::benchmark_case(1);
        run.signals = vec![
            ProductionSignal {
                kind: "retry".into(),
                ..ProductionSignal::default()
            },
            ProductionSignal {
                kind: "retry".into(),
                ..ProductionSignal::default()
            },
            ProductionSignal {
                kind: "thumbs_down".into(),
                ..ProductionSignal::default()
            },
        ];
        let summary = daily_summary(&[run]);
        assert_eq!(summary.total, 3);
        assert_eq!(summary.runs_with_signals, 1);
        assert_eq!(summary.by_type["retry"], 2);
        assert_eq!(summary.by_type["thumbs_down"], 1);
    }
}
