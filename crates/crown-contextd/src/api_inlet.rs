//! What the API hands to the pipeline: pauses, resumes and reports, as observations. A pause
//! goes through the pipeline, so the segment it closes is written, and a timed pause ends by itself.

use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use context_core::{Observation, ObservationKind, PauseOrigin, Timestamp};

use crate::shared::Shared;

#[derive(Debug, Clone)]
pub(crate) struct ApiInlet {
    shared: Arc<Mutex<Shared>>,
    observations: SyncSender<Observation>,
}

impl ApiInlet {
    pub(crate) const fn new(
        shared: Arc<Mutex<Shared>>,
        observations: SyncSender<Observation>,
    ) -> Self {
        Self {
            shared,
            observations,
        }
    }

    /// Pauses until [`Self::resume`], or for `seconds` when it is not zero.
    pub(crate) fn pause(&self, seconds: u64) {
        let Ok(mut shared) = self.shared.lock() else {
            return;
        };
        shared.paused = true;
        shared.pause_reason = Some(if seconds == 0 {
            "paused until resumed".to_owned()
        } else {
            format!("paused for {seconds} s")
        });
        shared.pause_generation += 1;
        let generation = shared.pause_generation;
        drop(shared);
        self.announce(true);
        if seconds > 0 {
            let pause = self.clone();
            let timer = std::thread::Builder::new()
                .name("context-pause-timer".to_owned())
                .spawn(move || {
                    std::thread::sleep(Duration::from_secs(seconds));
                    pause.resume_if_still(generation);
                });
            if let Err(error) = timer {
                tracing::warn!(%error, "no timer for the pause; it lasts until resumed");
            }
        }
    }

    pub(crate) fn resume(&self) {
        let Ok(mut shared) = self.shared.lock() else {
            return;
        };
        shared.pause_generation += 1;
        let was_paused = std::mem::replace(&mut shared.paused, false);
        shared.pause_reason = None;
        drop(shared);
        if was_paused {
            self.announce(false);
        }
    }

    /// Ends the pause that started `generation`, unless a later pause or resume replaced it.
    fn resume_if_still(&self, generation: u64) {
        let Ok(mut shared) = self.shared.lock() else {
            return;
        };
        if !shared.paused || shared.pause_generation != generation {
            return;
        }
        shared.paused = false;
        shared.pause_reason = None;
        drop(shared);
        self.announce(false);
    }

    /// Hands an observation that the API received to the pipeline.
    pub(crate) fn observe(&self, observation: Observation) {
        if self.observations.try_send(observation).is_err() {
            tracing::warn!("the pipeline is full or gone; an API observation is dropped");
        }
    }

    fn announce(&self, paused: bool) {
        let observation = Observation::new(
            Timestamp::now(),
            ObservationKind::Paused {
                paused,
                origin: PauseOrigin::Engine,
            },
        );
        if self.observations.send(observation).is_err() {
            tracing::warn!("the pipeline is gone; the pause reaches no segment");
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn pause_with_queue() -> (ApiInlet, mpsc::Receiver<Observation>, Arc<Mutex<Shared>>) {
        let shared = Arc::new(Mutex::new(Shared::new(true)));
        let (outlet, observations) = mpsc::sync_channel(8);
        (
            ApiInlet::new(Arc::clone(&shared), outlet),
            observations,
            shared,
        )
    }

    fn announced(observations: &mpsc::Receiver<Observation>) -> bool {
        match observations
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .kind
        {
            ObservationKind::Paused { paused, .. } => paused,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_pause_and_a_resume_reach_the_pipeline() {
        let (pause, observations, shared) = pause_with_queue();
        pause.pause(0);
        assert!(announced(&observations));
        assert!(shared.lock().unwrap().paused);
        pause.resume();
        assert!(!announced(&observations));
        assert!(!shared.lock().unwrap().paused);
    }

    #[test]
    fn a_timed_pause_ends_by_itself() {
        let (pause, observations, shared) = pause_with_queue();
        pause.pause(1);
        assert!(announced(&observations));
        assert!(!announced(&observations));
        assert!(!shared.lock().unwrap().paused);
    }

    #[test]
    fn a_new_pause_outlives_the_timer_of_the_old_one() {
        let (pause, observations, shared) = pause_with_queue();
        pause.pause(1);
        pause.pause(0);
        assert!(announced(&observations));
        assert!(announced(&observations));
        std::thread::sleep(Duration::from_millis(1_500));
        assert!(observations.try_recv().is_err());
        assert!(shared.lock().unwrap().paused);
    }
}
