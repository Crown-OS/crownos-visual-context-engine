//! Timing and size checks. The timings are only asserted in release builds:
//! `cargo test --release -p context-predict --test performance -- --nocapture`.

mod support;

use std::time::Instant;

use context_core::{Action, Micros, ProjectId, TimedAction, Timestamp};
use context_predict::{PredictionContext, Predictor, PredictorConfig};
use support::{FIRST_DAY, Random, focus, run};

const OBSERVE_BUDGET_NANOS: f64 = 1_000.0;
const PREDICT_BUDGET_NANOS: f64 = 5_000.0;
const MEMORY_BUDGET_BYTES: usize = 5 * 1024 * 1024;

/// About 500 distinct actions: 40 routines of 3 to 6 steps, and noise that follows a
/// Zipf-like law, as app use does.
fn workload(length: usize, seed: u64) -> Vec<(TimedAction, PredictionContext)> {
    let mut random = Random::new(seed);
    let routines: Vec<Vec<Action>> = (0..40)
        .map(|routine| {
            (0..3 + routine % 4)
                .map(|step| run(&format!("routine-{routine}-{step}")))
                .collect()
        })
        .collect();
    let mut stream = Vec::with_capacity(length);
    let mut seconds = FIRST_DAY;
    let mut session_start = true;
    while stream.len() < length {
        let mut actions = Vec::new();
        if random.below(3) == 0 {
            actions.extend(
                routines
                    .get(random.below(routines.len()))
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        } else {
            let rank = 1 + random.below(300);
            actions.push(focus(&format!("app-{}", 300 / rank)));
            actions.push(focus(&format!("app-{}", random.below(rank) + 300)));
        }
        let project = Some(ProjectId(random.below(4) as u64));
        for action in actions {
            seconds += 5 + random.below(90) as i64;
            let at = Timestamp::from_secs(seconds);
            let context = PredictionContext {
                project,
                at,
                utc_offset: Micros::ZERO,
                session_start,
            };
            session_start = false;
            stream.push((TimedAction::new(action, at), context));
        }
        if random.below(40) == 0 {
            seconds += 3 * 3_600;
            session_start = true;
        }
    }
    stream.truncate(length);
    stream
}

fn percentile(samples: &mut [u128], permille: usize) -> u128 {
    samples.sort_unstable();
    let index = samples.len().saturating_sub(1) * permille / 1000;
    samples.get(index).copied().unwrap_or_default()
}

#[test]
fn observe_and_predict_are_fast() {
    let stream = workload(60_000, 99);
    let (warm, measured) = stream.split_at(50_000);
    let mut predictor = Predictor::new(PredictorConfig::default());
    for (action, context) in warm {
        predictor.observe(action, context);
    }

    let started = Instant::now();
    for (action, context) in measured {
        predictor.observe(action, context);
    }
    let observe_nanos = started.elapsed().as_nanos() as f64 / measured.len() as f64;

    let mut observe_samples: Vec<u128> = Vec::with_capacity(measured.len());
    let mut copy = predictor.clone();
    for (action, context) in measured {
        let one = Instant::now();
        copy.observe(action, context);
        observe_samples.push(one.elapsed().as_nanos());
    }

    let mut predict_samples: Vec<u128> = Vec::with_capacity(measured.len());
    let mut returned = 0;
    let started = Instant::now();
    for (_, context) in measured {
        let one = Instant::now();
        returned += predictor.predict(context, 5).len();
        predict_samples.push(one.elapsed().as_nanos());
    }
    let predict_nanos = started.elapsed().as_nanos() as f64 / measured.len() as f64;

    println!(
        "observe: mean {observe_nanos:.0} ns, p50 {} ns, p99 {} ns, max {} ns",
        percentile(&mut observe_samples, 500),
        percentile(&mut observe_samples, 990),
        percentile(&mut observe_samples, 1000)
    );
    println!(
        "predict(5): mean {predict_nanos:.0} ns, p50 {} ns, p99 {} ns",
        percentile(&mut predict_samples, 500),
        percentile(&mut predict_samples, 990)
    );
    println!(
        "{} actions, {} contexts, {} bytes of tables",
        predictor.vocabulary().len(),
        predictor.context_count(),
        predictor.memory_bytes()
    );
    assert!(returned > 0);
    if !cfg!(debug_assertions) {
        assert!(
            observe_nanos < OBSERVE_BUDGET_NANOS,
            "observe takes {observe_nanos:.0} ns"
        );
        assert!(
            predict_nanos < PREDICT_BUDGET_NANOS,
            "predict takes {predict_nanos:.0} ns"
        );
    }
}

#[test]
fn a_full_table_stays_within_five_megabytes() {
    let config = PredictorConfig::default();
    let max_contexts = config.max_contexts;
    let mut predictor = Predictor::new(config);
    let mut random = Random::new(5);
    for step in 0..120_000 {
        let at = Timestamp::from_secs(FIRST_DAY + step * 10);
        let action = focus(&format!("app-{}", random.below(20_000)));
        predictor.observe(&TimedAction::new(action, at), &PredictionContext::new(at));
    }
    let bytes = predictor.memory_bytes();
    let snapshot = predictor
        .snapshot()
        .map(|snapshot| snapshot.len())
        .unwrap_or_default();
    println!(
        "{} contexts of at most {max_contexts}: {bytes} bytes of tables, snapshot {snapshot} bytes",
        predictor.context_count()
    );
    assert!(predictor.context_count() <= max_contexts);
    assert!(predictor.context_count() > max_contexts / 2);
    assert!(bytes <= MEMORY_BUDGET_BYTES, "{bytes} bytes");
}
