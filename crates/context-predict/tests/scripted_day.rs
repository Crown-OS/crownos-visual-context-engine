mod support;

use context_predict::{MiningConfig, Predictor, PredictorConfig, evaluate, mine_procedures};
use support::{ScriptedDays, context, routines};

const DAYS: i64 = 7;
/// A routine counts as seen a few times after this many sessions.
const WARM_SESSIONS: usize = 4;

/// Replays the days. In each session after the warm-up, it asks for the next action before
/// each routine step after the first. Returns (right, asked).
fn replay(predictor: &mut Predictor, days: &ScriptedDays) -> (usize, usize) {
    let (mut right, mut asked) = (0, 0);
    for (session_index, session) in days.sessions.iter().enumerate() {
        for (step, action) in session.actions.iter().enumerate() {
            let inside_routine = session
                .routine_spans
                .iter()
                .any(|(_, span)| span.start < step && step < span.end);
            if session_index >= WARM_SESSIONS && inside_routine {
                let predictions = predictor.predict(&context(action.at(), false), 3);
                asked += 1;
                if predictions.first().map(|prediction| prediction.action) == Some(action.action())
                {
                    right += 1;
                } else {
                    let offered: Vec<String> = predictions
                        .iter()
                        .map(|p| format!("{} {:.3} {:?}", p.action, p.probability, p.source))
                        .collect();
                    println!(
                        "session {session_index} step {step}: wanted {}, offered {offered:?}",
                        action.action()
                    );
                }
            }
            predictor.observe(action, &context(action.at(), step == 0));
        }
    }
    (right, asked)
}

#[test]
fn the_repeated_next_step_comes_first() {
    let days = ScriptedDays::generate(DAYS, 7);
    let mut predictor = Predictor::new(PredictorConfig::default());
    let (right, asked) = replay(&mut predictor, &days);
    println!("routine steps predicted first: {right} of {asked}");
    assert!(asked > 100);
    assert_eq!(right, asked);
}

#[test]
fn the_repeated_next_step_comes_first_for_other_noise() {
    for seed in 20..30 {
        let days = ScriptedDays::generate(DAYS, seed);
        let mut predictor = Predictor::new(PredictorConfig::default());
        let (right, asked) = replay(&mut predictor, &days);
        assert_eq!(right, asked, "seed {seed}");
    }
}

#[test]
fn the_routines_are_mined_as_procedures() {
    let days = ScriptedDays::generate(DAYS, 11);
    let procedures = mine_procedures(&days.sequences(), &MiningConfig::default());
    for routine in routines() {
        let found = procedures
            .iter()
            .find(|procedure| procedure.steps == routine);
        assert!(found.is_some(), "routine {routine:?} was not mined");
        let Some(found) = found else { continue };
        assert_eq!(i64::from(found.support), 2 * DAYS);
        assert_eq!(i64::from(found.distinct_days), DAYS);
        assert!(
            found
                .next_step_confidence
                .iter()
                .all(|confidence| *confidence == 1.0)
        );
    }
    println!("{} closed procedures mined", procedures.len());
}

#[test]
fn mined_procedures_keep_the_routines_first() {
    let history = ScriptedDays::generate(DAYS, 3);
    let procedures = mine_procedures(&history.sequences(), &MiningConfig::default());
    let mut predictor = Predictor::new(PredictorConfig::default());
    replay(&mut predictor, &history);
    predictor.set_procedures(&procedures);
    let next_days = ScriptedDays::generate(2, 5);
    let (right, asked) = replay(&mut predictor, &next_days);
    assert_eq!(right, asked);
}

#[test]
fn ppm_mix_beats_the_order_one_baseline() {
    let days = ScriptedDays::generate(DAYS, 13);
    let report = evaluate(&days.stream(), &PredictorConfig::default());
    println!("{report:#?}");
    assert!(report.ppm_mix.hit_at_3 > report.markov.hit_at_3);
    assert!(report.ppm_mix.hit_at_1 > report.markov.hit_at_1);
    assert!(report.ppm_mix.log_loss < report.markov.log_loss);
    assert!(report.ppm_mix.mrr > report.most_recent.mrr);
    assert!(report.ppm_mix.mrr > report.most_frequent.mrr);
}
