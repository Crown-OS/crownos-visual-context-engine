//! Values that the secrets vault knows, found in text before the engine stores it: a stored
//! key in any format becomes `<secret:NAME>`, even one that no detector knows. The vault
//! compares inside its own process and gives back only places and names. While it is locked or
//! not running, the detectors of the policy still run on all text, so the engine keeps
//! observing; the fail-closed rule of docs/09 §27 is for what goes to agents.

use std::time::{Duration, Instant};

use crownos_redact::{RedactError, SecretsMatcher, VaultMatch, redact_text_with_names};

/// How long the engine waits before it asks for a vault that was not there.
const RETRY_AFTER: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct VaultRedaction {
    matcher: Option<SecretsMatcher>,
    next_try: Option<Instant>,
}

impl std::fmt::Debug for VaultRedaction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VaultRedaction")
            .field("connected", &self.matcher.is_some())
            .finish()
    }
}

impl VaultRedaction {
    /// Replaces each value of the vault in `lines` with its name.
    pub(crate) fn redact(&mut self, lines: &mut [String]) {
        if lines.is_empty() {
            return;
        }
        let Some(matcher) = self.matcher() else {
            return;
        };
        let texts: Vec<&str> = lines.iter().map(String::as_str).collect();
        let found = match matcher.match_spans(&texts) {
            Ok(found) => found,
            Err(RedactError::Locked) => return,
            Err(error) => {
                tracing::debug!(%error, "the vault does not answer; the detectors still run");
                self.matcher = None;
                self.next_try = Some(Instant::now() + RETRY_AFTER);
                return;
            }
        };
        replace_matches(lines, &found);
    }

    fn matcher(&mut self) -> Option<&mut SecretsMatcher> {
        let may_try = self.next_try.is_none_or(|next| Instant::now() >= next);
        if self.matcher.is_none() && may_try {
            match SecretsMatcher::connect() {
                Ok(matcher) => self.matcher = Some(matcher),
                Err(_) => self.next_try = Some(Instant::now() + RETRY_AFTER),
            }
        }
        self.matcher.as_mut()
    }
}

fn replace_matches(lines: &mut [String], found: &[VaultMatch]) {
    for (index, line) in lines.iter_mut().enumerate() {
        let own: Vec<VaultMatch> = found
            .iter()
            .filter(|hit| hit.text_index == index)
            .cloned()
            .collect();
        if !own.is_empty() {
            *line = redact_text_with_names(line, &own).into_owned();
        }
    }
}
