use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use context_policy::find_secrets;
use context_store::BranchLine;
use crownos_redact::SecretsMatcher;

pub(crate) struct BranchGuard {
    pending: Option<JoinHandle<()>>,
}

impl BranchGuard {
    pub(crate) const fn new() -> Self {
        Self { pending: None }
    }

    pub(crate) fn clear(&mut self, rows: &[BranchLine]) -> bool {
        let names = rows
            .iter()
            .filter_map(|row| row.branch.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        names.is_empty() || self.check(names, || SecretsMatcher::connect().ok())
    }

    fn check(
        &mut self,
        names: String,
        connect: impl FnOnce() -> Option<SecretsMatcher> + Send + 'static,
    ) -> bool {
        if self
            .pending
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
        {
            return false;
        }
        if !find_secrets(&names).is_empty() {
            return false;
        }
        let (send, receive) = mpsc::sync_channel(1);
        let Ok(thread) = std::thread::Builder::new()
            .name("branch-vault".into())
            .spawn(move || {
                let clear = connect()
                    .and_then(|mut vault| vault.match_spans(&[&names]).ok())
                    .is_some_and(|hits| hits.is_empty());
                let _ = send.send(clear);
            })
        else {
            return false;
        };
        match receive.recv_timeout(Duration::from_millis(75)) {
            Ok(clear) => thread.join().is_ok() && clear,
            Err(_) => {
                self.pending = Some(thread);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crownos_ipc::{ServiceBuilder, blocking, postcard};
    use std::time::Instant;

    #[test]
    fn offline_and_stalled_checks_refuse() {
        let mut guard = BranchGuard::new();
        assert!(!guard.check("main".into(), || None));
        assert!(!guard.check("main".into(), || {
            std::thread::sleep(Duration::from_millis(200));
            None
        }));
        assert!(!guard.check("main".into(), || None));
    }

    #[test]
    #[ignore = "isolated vault IPC benchmark"]
    fn alternating_matches() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("branch-vault-{}", std::process::id()));
        std::fs::create_dir(&root)?;
        let mut server = ServiceBuilder::new("crownos-secrets")
            .directory(&root)
            .build()?;
        let worker = std::thread::spawn(move || {
            let mut n = 0;
            blocking::serve(&mut server, |server, peer, message| {
                n += 1;
                let bytes = if n % 2 == 0 {
                    postcard::to_stdvec(&[(0usize, 5usize, 11usize, "test")][..])?
                } else {
                    vec![0]
                };
                server.reply(peer, message.req_id, &bytes, Vec::new())?;
                Ok(n < 10_000)
            })
        });
        let mut guard = BranchGuard::new();
        let mut samples = Vec::new();
        for i in 1..=10_000 {
            let path = root.clone();
            let start = Instant::now();
            let clear = guard.check("feat/hidden".into(), move || {
                SecretsMatcher::connect_in(&path).ok()
            });
            assert_eq!(clear, i % 2 == 1);
            if !clear {
                samples.push(start.elapsed());
            }
        }
        worker
            .join()
            .map_err(|_| anyhow::anyhow!("fixture stopped"))??;
        samples.sort_unstable();
        eprintln!(
            "blocked p50 {:?} p99 {:?}",
            samples.get(2499),
            samples.get(4949)
        );
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
