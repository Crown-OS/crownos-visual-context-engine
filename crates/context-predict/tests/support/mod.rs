//! A synthetic "scripted day": five routines that share one hub action, with random noise
//! between them, two sessions a day.

#![allow(dead_code)]

use context_core::{Action, Label, Micros, ProjectId, TimedAction, Timestamp};
use context_predict::{ObservedAction, PredictionContext};

pub(crate) const FIRST_DAY: i64 = 1_764_576_000;
const DAY: i64 = 86_400;

/// A small deterministic generator (xorshift64*), so the tests need no extra crate.
pub(crate) struct Random(u64);

impl Random {
    pub(crate) const fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    pub(crate) const fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub(crate) fn below(&mut self, bound: usize) -> usize {
        (self.next() >> 33) as usize % bound.max(1)
    }
}

pub(crate) fn focus(app: &str) -> Action {
    Action::Focus {
        app: Label::new(app, false),
    }
}

pub(crate) fn run(command: &str) -> Action {
    Action::RunInTerminal {
        command_head: command.to_owned(),
    }
}

pub(crate) fn visit(site: &str) -> Action {
    Action::Visit {
        site: Label::new(site, false),
    }
}

pub(crate) fn open(doc_kind: &str) -> Action {
    Action::Open {
        doc_kind: doc_kind.to_owned(),
    }
}

pub(crate) fn routines() -> Vec<Vec<Action>> {
    let hub = focus("ghostty");
    vec![
        vec![open("rs"), hub.clone(), run("cargo test"), visit("docs.rs")],
        vec![
            visit("github.com"),
            hub.clone(),
            run("git pull"),
            run("cargo build"),
        ],
        vec![focus("slack"), hub.clone(), run("ssh"), run("htop")],
        vec![
            open("md"),
            hub.clone(),
            run("git add"),
            run("git commit"),
            run("git push"),
        ],
        vec![visit("crates.io"), hub, run("cargo update"), open("toml")],
    ]
}

fn noise_pool() -> Vec<Action> {
    let mut pool: Vec<Action> = (0..12).map(|app| focus(&format!("app-{app}"))).collect();
    pool.extend((0..8).map(|site| visit(&format!("site-{site}.example"))));
    pool.extend((0..3).map(|key| Action::Keybind {
        action: format!("action-{key}"),
    }));
    pool.extend([Action::TypeBurst, Action::Copy, Action::PasteBurst]);
    pool
}

/// One session: where each routine instance starts and ends in `actions`.
pub(crate) struct Session {
    pub(crate) actions: Vec<TimedAction>,
    pub(crate) routine_spans: Vec<(usize, std::ops::Range<usize>)>,
}

pub(crate) struct ScriptedDays {
    pub(crate) sessions: Vec<Session>,
}

impl ScriptedDays {
    pub(crate) fn generate(days: i64, seed: u64) -> Self {
        let mut random = Random::new(seed);
        let routines = routines();
        let noise = noise_pool();
        let mut sessions = Vec::new();
        for day in 0..days {
            for start_hour in [9, 14] {
                let mut seconds = FIRST_DAY + day * DAY + start_hour * 3_600;
                let mut actions = Vec::new();
                let mut routine_spans = Vec::new();
                let mut order: Vec<usize> = (0..routines.len()).collect();
                for index in (1..order.len()).rev() {
                    order.swap(index, random.below(index + 1));
                }
                let mut push = |action: &Action, random: &mut Random| {
                    seconds += 20 + random.below(40) as i64;
                    actions.push(TimedAction::new(
                        action.clone(),
                        Timestamp::from_secs(seconds),
                    ));
                    actions.len()
                };
                let mut length = 0;
                for routine_index in order {
                    for _ in 0..4 + random.below(3) {
                        if let Some(action) = noise.get(random.below(noise.len())) {
                            length = push(action, &mut random);
                        }
                    }
                    let start = length;
                    for action in routines.get(routine_index).into_iter().flatten() {
                        length = push(action, &mut random);
                    }
                    routine_spans.push((routine_index, start..length));
                }
                sessions.push(Session {
                    actions,
                    routine_spans,
                });
            }
        }
        Self { sessions }
    }

    pub(crate) fn stream(&self) -> Vec<ObservedAction> {
        self.sessions
            .iter()
            .flat_map(|session| {
                session
                    .actions
                    .iter()
                    .enumerate()
                    .map(|(step, action)| ObservedAction {
                        action: action.clone(),
                        context: context(action.at(), step == 0),
                    })
            })
            .collect()
    }

    pub(crate) fn sequences(&self) -> Vec<Vec<TimedAction>> {
        self.sessions
            .iter()
            .map(|session| session.actions.clone())
            .collect()
    }
}

pub(crate) const fn context(at: Timestamp, session_start: bool) -> PredictionContext {
    PredictionContext {
        project: Some(ProjectId(1)),
        at,
        utc_offset: Micros::ZERO,
        session_start,
    }
}
