//! Retrieval runs on its own thread, so `context_pack` never waits for a search (docs/09
//! §25.3). It embeds each closed segment, and when a segment opens it finds the related
//! memories of its document: earlier segments of the same document, keyword hits on its title,
//! and its nearest vectors, fused by reciprocal rank. The result waits in shared memory.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use context_core::{Segment, SegmentId, Timestamp};
use context_infer::{ContextTasks, EmbedPurpose, Job, Priority};
use context_infer_client::InferdClient;
use context_protocol::{RelatedMemory, Trust};
use context_store::{Store, Write, WriteHandle};
use context_vectors::{BitCode, BitIndex, Int8Code, quantize, reciprocal_rank_fusion, rescore};

use crate::shared::Shared;

const QUEUE_DEPTH: usize = 256;
const STOP_POLL: Duration = Duration::from_millis(500);
const EMBED_BUDGET: Duration = Duration::from_secs(10);
const QUERY_BUDGET: Duration = Duration::from_secs(2);
const RELATED_COUNT: usize = 8;
const LIST_LENGTH: u32 = 20;
const VECTOR_CANDIDATES: usize = 200;
const FUSION_K: f32 = 60.0;
const TITLE_TERMS: usize = 3;
const MIN_TERM_LENGTH: usize = 4;

/// The related memories of one document, as retrieval last found them.
#[derive(Debug, Clone, Default)]
pub(crate) struct RelatedCache {
    pub(crate) doc_key: String,
    pub(crate) memories: Vec<RelatedMemory>,
}

#[derive(Debug)]
pub(crate) enum RetrievalJob {
    Embed(SegmentId),
    Relate(Box<Segment>, u64),
}

/// The sending side, which the pipeline holds.
#[derive(Debug, Clone)]
pub(crate) struct RetrievalHandle {
    jobs: SyncSender<RetrievalJob>,
}

impl RetrievalHandle {
    pub(crate) fn embed(&self, segment: SegmentId) {
        let _ = self.jobs.try_send(RetrievalJob::Embed(segment));
    }

    pub(crate) fn relate(&self, segment: &Segment, generation: u64) {
        let _ = self
            .jobs
            .try_send(RetrievalJob::Relate(Box::new(segment.clone()), generation));
    }
}

pub(crate) struct Retrieval {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Retrieval {
    pub(crate) fn spawn(
        state_dir: PathBuf,
        inferd: Option<InferdClient>,
        shared: Arc<Mutex<Shared>>,
        writes: WriteHandle,
    ) -> std::io::Result<(Self, RetrievalHandle)> {
        let (jobs, queue) = mpsc::sync_channel(QUEUE_DEPTH);
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("context-retrieval".to_owned())
            .spawn({
                let stop = Arc::clone(&stop);
                move || run(&state_dir, inferd.as_ref(), &shared, &writes, &queue, &stop)
            })?;
        Ok((
            Self {
                stop,
                thread: Some(thread),
            },
            RetrievalHandle { jobs },
        ))
    }

    pub(crate) fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker<'a> {
    store: Store,
    inferd: Option<&'a InferdClient>,
    space: Option<String>,
    index: BitIndex,
    writes: &'a WriteHandle,
}

fn run(
    state_dir: &Path,
    inferd: Option<&InferdClient>,
    shared: &Mutex<Shared>,
    writes: &WriteHandle,
    queue: &Receiver<RetrievalJob>,
    stop: &AtomicBool,
) {
    let store = match Store::open_dir(state_dir) {
        Ok(store) => store,
        Err(error) => {
            tracing::warn!(%error, "retrieval has no store; the context pack has no related memories");
            return;
        }
    };
    let space = inferd.and_then(|inferd| inferd.embed_space().map(|space| space.to_string()));
    let mut revision = store.deletion_revision().ok();
    let mut index = BitIndex::default();
    if let Some(space) = &space {
        match store.vector_bits(space) {
            Ok(rows) => {
                for (id, bits) in rows {
                    index.insert(id, BitCode::from_bytes(&bits));
                }
            }
            Err(error) => tracing::warn!(%error, "the stored vectors were not read"),
        }
    }
    let mut worker = Worker {
        store,
        inferd,
        space,
        index,
        writes,
    };
    while !stop.load(Ordering::Relaxed) {
        let next = worker.store.deletion_revision().ok();
        if revision != next {
            worker.index = BitIndex::default();
            revision = next;
            if let Some(space) = &worker.space
                && let Ok(rows) = worker.store.vector_bits(space)
            {
                for (id, bits) in rows {
                    worker.index.insert(id, BitCode::from_bytes(&bits));
                }
            }
        }
        match queue.recv_timeout(STOP_POLL) {
            Ok(RetrievalJob::Embed(segment)) => worker.embed(segment),
            Ok(RetrievalJob::Relate(segment, generation)) => {
                if !shared
                    .lock()
                    .is_ok_and(|live| live.generation == generation)
                {
                    continue;
                }
                let memories = worker.related(&segment);
                if let Ok(mut shared) = shared.lock()
                    && shared.generation == generation
                {
                    shared.related = RelatedCache {
                        doc_key: segment.doc_key.to_string(),
                        memories,
                    };
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

impl Worker<'_> {
    fn vector_of(
        &self,
        text: String,
        purpose: EmbedPurpose,
        job: Job,
    ) -> Option<(BitCode, Int8Code)> {
        let inferd = self.inferd?;
        let embedded = inferd
            .embed_text(vec![text], purpose, job)
            .map_err(|error| tracing::debug!(%error, "no embedding"))
            .ok()?;
        let row = embedded.embeddings.rows().next()?;
        quantize(row).ok()
    }

    fn embed(&mut self, segment: SegmentId) {
        let Some(space) = self.space.clone() else {
            return;
        };
        let Ok(Some(document)) = self.store.segment_document(segment) else {
            return;
        };
        let Some((bits, int8)) = self.vector_of(
            document,
            EmbedPurpose::Document,
            Job::within(EMBED_BUDGET, Priority::Background),
        ) else {
            return;
        };
        let _ = self.writes.send(Write::SegmentVector {
            segment,
            space,
            bits: bits.to_bytes(),
            int8: int8.to_bytes(),
        });
        self.index.insert(segment.0 as i64, bits);
    }

    fn related(&self, segment: &Segment) -> Vec<RelatedMemory> {
        let doc_key = segment.doc_key.to_string();
        let same_document = self
            .store
            .segments_of_document(&doc_key, segment.id, LIST_LENGTH)
            .unwrap_or_default();
        let keyword = title_terms(&segment.title)
            .map(|terms| {
                let mut ids: Vec<i64> = Vec::new();
                for hit in self
                    .store
                    .search_text(&terms, LIST_LENGTH)
                    .unwrap_or_default()
                {
                    let id = hit.segment_id.0 as i64;
                    if id != segment.id.0 as i64 && !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                ids
            })
            .unwrap_or_default();
        let nearest = self.nearest(segment);
        let fused = reciprocal_rank_fusion(&[nearest, keyword, same_document], FUSION_K);
        let now = Timestamp::now();
        fused
            .into_iter()
            .take(RELATED_COUNT)
            .filter_map(|(id, score)| {
                let row = self
                    .store
                    .segment(SegmentId(id.unsigned_abs()))
                    .ok()
                    .flatten()?;
                Some(RelatedMemory {
                    segment_id: row.segment.id.0,
                    title: row.segment.title,
                    doc_key: row.segment.doc_key.to_string(),
                    seconds_ago: u64::try_from(
                        (now.0 - row.segment.range.end.0).max(0) / 1_000_000,
                    )
                    .unwrap_or(0),
                    score,
                    trust: Trust::UntrustedScreen,
                })
            })
            .collect()
    }

    fn nearest(&self, segment: &Segment) -> Vec<i64> {
        let Some(space) = &self.space else {
            return Vec::new();
        };
        if self.index.is_empty() {
            return Vec::new();
        }
        let query = format!("{}\n{}", segment.title, segment.doc_key);
        let Some((bits, int8)) = self.vector_of(
            query,
            EmbedPurpose::Query,
            Job::within(QUERY_BUDGET, Priority::Interactive),
        ) else {
            return Vec::new();
        };
        let excluded = Some(segment.id.0 as i64);
        let candidates: Vec<(i64, Int8Code)> = self
            .index
            .candidates(&bits, VECTOR_CANDIDATES, excluded)
            .into_iter()
            .filter_map(|id| {
                let bytes = self.store.vector_int8(id, space).ok().flatten()?;
                Some((id, Int8Code::from_bytes(&bytes)?))
            })
            .collect();
        rescore(&int8, candidates)
            .into_iter()
            .take(LIST_LENGTH as usize)
            .map(|neighbour| neighbour.id)
            .collect()
    }
}

/// The longest words of a title, as a keyword query that the text index can match.
fn title_terms(title: &str) -> Option<String> {
    let mut words: Vec<&str> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= MIN_TERM_LENGTH)
        .collect();
    words.sort_by_key(|word| std::cmp::Reverse(word.len()));
    words.dedup();
    let terms: Vec<&str> = words.into_iter().take(TITLE_TERMS).collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_title_gives_its_longest_words() {
        assert_eq!(
            title_terms("Fix the damage tracker · Pull Request #412 · crown-os/crownpositor"),
            Some("crownpositor tracker Request".to_owned())
        );
        assert_eq!(title_terms("a b c"), None);
    }
}
