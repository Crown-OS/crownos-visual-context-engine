use context_core::{Action, ActionSymbol, Micros};

use crate::predictor::Predictor;
use crate::predictor::keys::sequence_key_after;

impl Predictor {
    /// Interns `action`. A new action that is the antecedent of a successor prior also gets
    /// the prior pseudo-count for its consequent, and so on down the chain of priors.
    pub(crate) fn intern(&mut self, action: &Action, active: Micros) -> ActionSymbol {
        let known_before = self.vocabulary.len();
        let symbol = self.vocabulary.intern(action).specific;
        if self.vocabulary.len() > known_before && !self.config.priors.is_empty() {
            self.seed_priors(action, active);
        }
        symbol
    }

    fn seed_priors(&mut self, action: &Action, active: Micros) {
        let increment = self.config.prior_count * self.sequence_decay.increment(active);
        let Self {
            config,
            vocabulary,
            table,
            ..
        } = self;
        let mut pending = vec![action];
        while let Some(antecedent) = pending.pop() {
            let Some(antecedent_symbol) = vocabulary.lookup(antecedent).map(|pair| pair.specific)
            else {
                continue;
            };
            for prior in config
                .priors
                .iter()
                .filter(|prior| prior.antecedent == *antecedent)
            {
                let known_before = vocabulary.len();
                let consequent = vocabulary.intern(&prior.consequent).specific;
                if vocabulary.len() > known_before {
                    pending.push(&prior.consequent);
                }
                if let Some(slots) = table.get_or_insert(sequence_key_after(antecedent_symbol)) {
                    slots.add(consequent.0, increment);
                }
            }
        }
    }
}
