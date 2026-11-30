#![allow(clippy::indexing_slicing)]

use context_core::{Action, Label, Micros, TimedAction, Timestamp};

use super::*;

const DAY: i64 = 86_400;

fn focus(app: &str) -> Action {
    Action::Focus {
        app: Label::new(app, false),
    }
}

fn sequence(day: i64, actions: &[Action], step_seconds: i64) -> Vec<TimedAction> {
    actions
        .iter()
        .enumerate()
        .map(|(step, action)| {
            let at = Timestamp::from_secs(1_764_576_000 + day * DAY + step as i64 * step_seconds);
            TimedAction::new(action.clone(), at)
        })
        .collect()
}

fn routine() -> Vec<Action> {
    vec![focus("zed"), focus("ghostty"), focus("firefox")]
}

#[test]
fn a_routine_on_several_days_is_found_and_closed() {
    let sequences: Vec<_> = (0..4).map(|day| sequence(day, &routine(), 30)).collect();
    let procedures = mine_procedures(&sequences, &MiningConfig::default());
    assert_eq!(procedures.len(), 1);
    assert_eq!(procedures[0].steps, routine());
    assert_eq!(procedures[0].support, 4);
    assert_eq!(procedures[0].distinct_days, 4);
    assert_eq!(procedures[0].next_step_confidence, [1.0, 1.0]);
}

#[test]
fn one_day_is_not_enough() {
    let sequences: Vec<_> = (0..5).map(|_| sequence(0, &routine(), 30)).collect();
    assert!(mine_procedures(&sequences, &MiningConfig::default()).is_empty());
}

#[test]
fn gaps_are_limited_in_actions_and_in_time() {
    let with_noise = |day: i64, noise: usize| {
        let mut actions = vec![focus("zed")];
        actions.extend((0..noise).map(|step| focus(&format!("noise-{day}-{step}"))));
        actions.push(focus("firefox"));
        sequence(day, &actions, 30)
    };
    let near: Vec<_> = (0..4).map(|day| with_noise(day, 3)).collect();
    assert_eq!(mine_procedures(&near, &MiningConfig::default()).len(), 1);
    let far: Vec<_> = (0..4).map(|day| with_noise(day, 4)).collect();
    assert!(mine_procedures(&far, &MiningConfig::default()).is_empty());
    let slow: Vec<_> = (0..4).map(|day| sequence(day, &routine(), 400)).collect();
    assert!(mine_procedures(&slow, &MiningConfig::default()).is_empty());
}

#[test]
fn confidence_is_the_support_ratio_of_prefixes() {
    let mut sequences: Vec<_> = (0..4).map(|day| sequence(day, &routine(), 30)).collect();
    sequences.extend((4..6).map(|day| sequence(day, &[focus("zed"), focus("ghostty")], 30)));
    let procedures = mine_procedures(&sequences, &MiningConfig::default());
    let full = procedures
        .iter()
        .find(|procedure| procedure.steps == routine());
    assert!(full.is_some());
    let Some(full) = full else { return };
    assert_eq!(full.next_step_confidence, [1.0, 4.0 / 6.0]);
    assert!(
        procedures
            .iter()
            .any(|procedure| procedure.steps.len() == 2 && procedure.support == 6)
    );
}

#[test]
fn patterns_of_context_symbols_only_are_dropped() {
    let actions = [Action::Copy, Action::PasteBurst, Action::TypeBurst];
    let sequences: Vec<_> = (0..4).map(|day| sequence(day, &actions, 30)).collect();
    assert!(mine_procedures(&sequences, &MiningConfig::default()).is_empty());
    let mixed = [Action::Copy, focus("chat"), Action::PasteBurst];
    let sequences: Vec<_> = (0..4).map(|day| sequence(day, &mixed, 30)).collect();
    assert_eq!(
        mine_procedures(&sequences, &MiningConfig::default()).len(),
        1
    );
}

#[test]
fn the_support_threshold_grows_with_the_sequence_count() {
    let config = MiningConfig::default();
    assert_eq!(config.support_threshold(10), 3);
    assert_eq!(config.support_threshold(1_000), 10);
    let strict = MiningConfig {
        utc_offset: Micros::ZERO,
        min_support_percent: 50,
        ..config
    };
    assert_eq!(strict.support_threshold(9), 5);
}
