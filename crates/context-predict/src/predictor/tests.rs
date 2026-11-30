#![allow(clippy::indexing_slicing)]

use context_core::{Action, Label, Micros, ProjectId, TimedAction, Timestamp};

use super::*;
use crate::error::PredictError;
use crate::prediction::Expert;

const START: i64 = 1_764_576_000;

fn focus(app: &str) -> Action {
    Action::Focus {
        app: Label::new(app, false),
    }
}

fn run(command: &str) -> Action {
    Action::RunInTerminal {
        command_head: command.to_owned(),
    }
}

struct Clock {
    seconds: i64,
}

impl Clock {
    fn tick(&mut self) -> Timestamp {
        self.seconds += 30;
        Timestamp::from_secs(self.seconds)
    }
}

fn observe_all(predictor: &mut Predictor, clock: &mut Clock, actions: &[Action]) {
    for action in actions {
        let at = clock.tick();
        predictor.observe(
            &TimedAction::new(action.clone(), at),
            &PredictionContext::new(at),
        );
    }
}

fn top(predictor: &Predictor, clock: &Clock) -> Option<Action> {
    let context = PredictionContext::new(Timestamp::from_secs(clock.seconds + 30));
    predictor
        .predict(&context, 1)
        .first()
        .map(|prediction| prediction.action.clone())
}

fn cycle() -> [Action; 3] {
    [focus("zed"), run("cargo test"), focus("firefox")]
}

#[test]
fn a_repeated_cycle_is_learned() {
    let mut predictor = Predictor::new(PredictorConfig::default());
    let mut clock = Clock { seconds: START };
    for _ in 0..5 {
        observe_all(&mut predictor, &mut clock, &cycle());
    }
    observe_all(&mut predictor, &mut clock, &[focus("zed")]);
    assert_eq!(top(&predictor, &clock), Some(run("cargo test")));
}

#[test]
fn probabilities_are_ordered_and_bounded() {
    let mut predictor = Predictor::new(PredictorConfig::default());
    let mut clock = Clock { seconds: START };
    for _ in 0..4 {
        observe_all(&mut predictor, &mut clock, &cycle());
    }
    let predictions = predictor.predict(&PredictionContext::new(clock.tick()), 5);
    assert!(!predictions.is_empty() && predictions.len() <= 5);
    assert!(
        predictions
            .windows(2)
            .all(|pair| pair[0].probability >= pair[1].probability)
    );
    let total: f32 = predictions
        .iter()
        .map(|prediction| prediction.probability)
        .sum();
    assert!(total <= 1.0 + 1e-4);
    assert!(
        predictions
            .iter()
            .all(|prediction| prediction.probability > 0.0)
    );
    assert!(
        predictor
            .predict(&PredictionContext::new(clock.tick()), 0)
            .is_empty()
    );
}

#[test]
fn repeats_collapse_and_the_last_action_is_never_predicted() {
    let mut predictor = Predictor::new(PredictorConfig::default());
    let mut clock = Clock { seconds: START };
    observe_all(
        &mut predictor,
        &mut clock,
        &[focus("zed"), focus("zed"), focus("zed")],
    );
    assert_eq!(predictor.history.len(), 1);
    observe_all(
        &mut predictor,
        &mut clock,
        &[focus("firefox"), focus("zed")],
    );
    let predictions = predictor.predict(&PredictionContext::new(clock.tick()), 5);
    assert!(
        predictions
            .iter()
            .all(|prediction| *prediction.action != focus("zed"))
    );
}

#[test]
fn context_only_actions_are_never_targets() {
    let mut predictor = Predictor::new(PredictorConfig::default());
    let mut clock = Clock { seconds: START };
    for _ in 0..5 {
        observe_all(
            &mut predictor,
            &mut clock,
            &[focus("zed"), Action::TypeBurst, Action::Copy],
        );
    }
    observe_all(&mut predictor, &mut clock, &[focus("zed")]);
    let predictions = predictor.predict(&PredictionContext::new(clock.tick()), 5);
    assert!(
        predictions
            .iter()
            .all(|prediction| !prediction.action.is_context_only())
    );
}

#[test]
fn a_successor_prior_is_offered_before_any_evidence() {
    let mut predictor = Predictor::new(PredictorConfig::default());
    let mut clock = Clock { seconds: START };
    observe_all(
        &mut predictor,
        &mut clock,
        &[focus("ghostty"), run("git commit")],
    );
    let predictions = predictor.predict(&PredictionContext::new(clock.tick()), 3);
    let push = predictions
        .iter()
        .find(|prediction| *prediction.action == run("git push"));
    assert_eq!(
        push.map(|prediction| prediction.source),
        Some(Expert::Sequence)
    );
}

#[test]
fn session_starts_learn_the_time_of_day() {
    let mut predictor = Predictor::new(PredictorConfig::default());
    let day = 86_400;
    for day_number in 0..6 {
        let morning = START + day_number * day + 9 * 3_600;
        for (step, action) in [focus("thunderbird"), focus("zed"), run("cargo build")]
            .into_iter()
            .chain((0..6).map(|step| focus(&format!("noise-{day_number}-{step}"))))
            .enumerate()
        {
            let at = Timestamp::from_secs(morning + 60 * step as i64);
            let context = PredictionContext {
                session_start: step == 0,
                ..PredictionContext::new(at)
            };
            predictor.observe(&TimedAction::new(action, at), &context);
        }
    }
    let next_morning = Timestamp::from_secs(START + 6 * day + 9 * 3_600);
    let context = PredictionContext {
        session_start: true,
        ..PredictionContext::new(next_morning)
    };
    let predictions = predictor.predict(&context, 1);
    assert_eq!(
        predictions.first().map(|prediction| prediction.action),
        Some(&focus("thunderbird"))
    );
}

#[test]
fn projects_keep_their_own_habits() {
    let mut predictor = Predictor::new(PredictorConfig::default());
    let mut clock = Clock { seconds: START };
    let in_project = |project: u64, at: Timestamp| PredictionContext {
        project: Some(ProjectId(project)),
        ..PredictionContext::new(at)
    };
    let mut state = 12_345u32;
    for _ in 0..30 {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let (project, next) = if (state >> 16) & 1 == 0 {
            (1, run("cargo test"))
        } else {
            (2, run("npm test"))
        };
        for action in [focus("ghostty"), next, focus("zed")] {
            let at = clock.tick();
            predictor.observe(&TimedAction::new(action, at), &in_project(project, at));
        }
    }
    let at = clock.tick();
    predictor.observe(&TimedAction::new(focus("ghostty"), at), &in_project(2, at));
    let predictions = predictor.predict(&in_project(2, clock.tick()), 2);
    assert_eq!(
        predictions.first().map(|prediction| prediction.action),
        Some(&run("npm test"))
    );
}

#[test]
fn procedures_predict_their_next_step() {
    let mut predictor = Predictor::new(PredictorConfig::default());
    let mut clock = Clock { seconds: START };
    observe_all(
        &mut predictor,
        &mut clock,
        &[focus("zed"), run("make"), focus("browser")],
    );
    let procedure = Procedure {
        steps: vec![focus("zed"), run("make"), focus("browser"), run("deploy")],
        support: 5,
        distinct_days: 3,
        next_step_confidence: vec![1.0, 1.0, 0.9],
    };
    predictor.set_procedures(std::slice::from_ref(&procedure));
    let predictions = predictor.predict(&PredictionContext::new(clock.tick()), 1);
    assert_eq!(
        predictions.first().map(|prediction| prediction.action),
        Some(&run("deploy"))
    );
    assert_eq!(
        predictions.first().map(|prediction| prediction.source),
        Some(Expert::Procedure)
    );
    predictor.set_procedures(&[]);
    assert!(predictor.procedure_prefixes.is_empty());
}

#[test]
fn old_habits_decay_on_active_time() {
    let config = PredictorConfig {
        idle_gap: Micros::from_secs(30 * 86_400),
        priors: Vec::new(),
        ..PredictorConfig::default()
    };
    let mut predictor = Predictor::new(config);
    let mut clock = Clock { seconds: START };
    for _ in 0..10 {
        observe_all(&mut predictor, &mut clock, &[focus("zed"), focus("old")]);
    }
    clock.seconds += 90 * 86_400;
    for _ in 0..2 {
        observe_all(&mut predictor, &mut clock, &[focus("zed"), focus("new")]);
    }
    observe_all(&mut predictor, &mut clock, &[focus("zed")]);
    assert_eq!(top(&predictor, &clock), Some(focus("new")));
}

#[test]
fn snapshots_restore_the_same_predictions() {
    let mut predictor = Predictor::new(PredictorConfig::default());
    let mut clock = Clock { seconds: START };
    for _ in 0..30 {
        observe_all(&mut predictor, &mut clock, &cycle());
    }
    predictor.recalibrate();
    let bytes = predictor.snapshot();
    assert!(bytes.is_ok());
    let Ok(bytes) = bytes else { return };
    let restored = Predictor::restore(&bytes);
    assert!(restored.is_ok());
    let Ok(restored) = restored else { return };
    let context = PredictionContext::new(clock.tick());
    assert_eq!(
        predictor.predict(&context, 5),
        restored.predict(&context, 5)
    );
    assert_eq!(predictor.temperature(), restored.temperature());

    assert!(matches!(
        Predictor::restore(&[]),
        Err(PredictError::EmptySnapshot)
    ));
    let mut future = bytes.clone();
    future[0] = 99;
    assert!(matches!(
        Predictor::restore(&future),
        Err(PredictError::SnapshotVersion { found: 99, .. })
    ));
    assert!(matches!(
        Predictor::restore(&bytes[..bytes.len() / 2]),
        Err(PredictError::Snapshot(_))
    ));
}

#[test]
fn the_context_table_stays_within_its_capacity() {
    let config = PredictorConfig {
        max_contexts: 256,
        ..PredictorConfig::default()
    };
    let mut predictor = Predictor::new(config);
    let mut clock = Clock { seconds: START };
    let actions: Vec<Action> = (0..2_000)
        .map(|step| focus(&format!("app-{}", step * 7919 % 613)))
        .collect();
    observe_all(&mut predictor, &mut clock, &actions);
    assert!(predictor.context_count() <= 256);
    assert!(predictor.context_count() > 200);
}

#[test]
fn the_targeted_likelihoods_match_the_full_distribution() {
    let mut predictor = Predictor::new(PredictorConfig::default());
    let mut clock = Clock { seconds: START };
    for round in 0..40 {
        observe_all(&mut predictor, &mut clock, &cycle());
        observe_all(
            &mut predictor,
            &mut clock,
            &[focus(&format!("noise-{}", round % 7))],
        );
    }
    let context = PredictionContext::new(clock.tick());
    let keys = predictor.keys(&context, context.at);
    let active = predictor.active_time;
    let mixture = predictor.mixture(&keys, active, predictor.weights(false));
    for action in [
        focus("zed"),
        run("cargo test"),
        focus("noise-3"),
        focus("never seen"),
    ] {
        let observed = predictor.lookup(&action).map(|symbol| symbol.0);
        let full = mixture.expert_likelihoods(observed);
        let targeted = predictor.expert_likelihoods(&keys, active, observed);
        for (full, targeted) in full.iter().zip(&targeted) {
            assert!(
                (full - targeted).abs() < 1e-7,
                "{action}: {full} != {targeted}"
            );
        }
    }
}
