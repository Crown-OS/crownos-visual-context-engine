use std::sync::{
    Arc,
    mpsc::{self, Receiver, RecvTimeoutError, TrySendError},
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::access::Grants;
use context_collect::{FocusedRead, a11y::read_focused};
use context_policy::{Policy, find_secrets};
use context_protocol::FocusedReply;
use crownos_config::schema::{AppKey, Scope};
use crownos_ipc::PeerId;
use crownos_redact::SecretsMatcher;

const BUDGET: Duration = Duration::from_millis(500);

pub(crate) struct Reader {
    policy: Arc<Policy>,
    active: Option<Job>,
}

struct Job {
    owner: PeerId,
    generation: u64,
    deadline: Instant,
    reply: Receiver<Vec<String>>,
    worker: JoinHandle<()>,
}

impl Reader {
    pub(crate) fn new(policy: Policy) -> Self {
        Self {
            policy: Arc::new(policy),
            active: None,
        }
    }

    pub(crate) fn request(
        &mut self,
        peer: PeerId,
        start: bool,
        grants: Grants,
        key: Option<AppKey>,
    ) -> FocusedReply {
        if start {
            if self
                .active
                .as_ref()
                .is_some_and(|job| !job.worker.is_finished())
            {
                return FocusedReply::Unavailable;
            }
            let generation = grants.generation();
            let deadline = Instant::now() + BUDGET;
            let policy = self.policy.clone();
            // A rendezvous leaves no cached reply when the caller goes away.
            let (sender, reply) = mpsc::sync_channel(0);
            let Ok(worker) = std::thread::Builder::new()
                .name("focused-read".into())
                .spawn(move || {
                    let allowed = || {
                        let scopes = grants.of_key(key.clone()).scopes;
                        Instant::now() < deadline
                            && grants.generation() == generation
                            && scopes.contains(Scope::Metadata)
                            && scopes.contains(Scope::Text)
                    };
                    let Some((mut snapshot, mut lines)) = read(&policy, allowed) else {
                        return;
                    };
                    while allowed() && snapshot.still_current() && allowed() {
                        match sender.try_send(lines) {
                            Err(TrySendError::Full(pending)) => lines = pending,
                            _ => return,
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                })
            else {
                return FocusedReply::Unavailable;
            };
            self.active = Some(Job {
                owner: peer,
                generation,
                deadline,
                reply,
                worker,
            });
            return FocusedReply::Pending;
        }
        let Some(job) = &self.active else {
            return FocusedReply::Unavailable;
        };
        if job.owner != peer
            || job.generation != grants.generation()
            || Instant::now() >= job.deadline
        {
            return FocusedReply::Unavailable;
        }
        match job.reply.recv_timeout(Duration::from_millis(2)) {
            Ok(lines) if job.generation == grants.generation() && Instant::now() < job.deadline => {
                FocusedReply::Accessibility { lines }
            }
            Err(RecvTimeoutError::Timeout) => FocusedReply::Pending,
            _ => FocusedReply::Unavailable,
        }
    }
}

pub(crate) fn terminal(app_id: &str) -> bool {
    matches!(
        app_id.to_ascii_lowercase().as_str(),
        "kitty"
            | "alacritty"
            | "foot"
            | "org.kde.konsole"
            | "com.mitchellh.ghostty"
            | "org.gnome.terminal"
            | "org.wezfurlong.wezterm"
    )
}

fn read(policy: &Policy, allowed: impl Fn() -> bool) -> Option<(FocusedRead, Vec<String>)> {
    if !allowed() {
        return None;
    }
    let mut snapshot = FocusedRead::open().ok()?;
    let window = snapshot.window();
    if window.is_on_agent_workspace()
        || !policy.judge(window).allows_text()
        || !terminal(&window.app_id)
    {
        return None;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let lines = runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_millis(350),
            read_focused(&mut snapshot, &allowed),
        )
        .await
        .ok()?
    })?;
    if !allowed()
        || !safe(&lines, |text| {
            Some(
                SecretsMatcher::connect()
                    .ok()?
                    .match_spans(&[text])
                    .ok()?
                    .is_empty(),
            )
        })
    {
        return None;
    }
    Some((snapshot, lines))
}

fn safe(lines: &[String], vault_clear: impl FnOnce(&str) -> Option<bool>) -> bool {
    if lines.is_empty()
        || lines.len() > 80
        || lines
            .iter()
            .any(|line| line.len() > 512 || line.chars().any(char::is_control))
    {
        return false;
    }
    let text = lines.join("\n");
    text.len() <= 4096 && find_secrets(&text).is_empty() && vault_clear(&text) == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_secrets_locked_vault_controls_and_scrollback() {
        let line = ["$ cargo check".to_owned()];
        assert!(safe(&line, |_| Some(true)));
        assert!(!safe(&line, |_| None));
        assert!(!safe(&line, |_| Some(false)));
        for lines in [
            vec!["export GITHUB_TOKEN=ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghij".into()],
            vec!["text".into(); 500],
            vec!["a".repeat(512); 9],
            vec!["ok\rnew".into()],
        ] {
            assert!(!safe(&lines, |_| Some(true)));
        }
    }

    #[test]
    fn a_grant_reload_invalidates_an_inflight_read() {
        let grants = Grants::default();
        let started = grants.generation();
        grants.replace(crownos_config::schema::ContextAccess::default());
        assert_ne!(started, grants.generation());
    }

    #[test]
    #[ignore = "isolated policy scan without vault IPC"]
    fn scan_four_kib() {
        let lines = vec!["cargo check ".repeat(21); 16];
        let mut times = Vec::new();
        for _ in 0..1000 {
            let start = Instant::now();
            assert!(safe(&lines, |_| Some(true)));
            times.push(start.elapsed());
        }
        times.sort_unstable();
        eprintln!("scan p50 {:?} p99 {:?}", times.get(500), times.get(990));
    }
}
