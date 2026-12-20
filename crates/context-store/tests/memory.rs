#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use context_core::{
    ActivityLabel, DocKey, InputProfile, Micros, Segment, SegmentId, SegmentState, TextSource,
    TimeRange, Timestamp,
};
use context_semantic::{EntityKind, EntityName};
use context_store::{ActionRow, Store, SuggestionOutcome, TextLine, Write, Writer};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("context-memory-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn env_segment(id: u64, end: i64) -> Segment {
    Segment {
        id: SegmentId(id),
        episode: None,
        app_key: "code".into(),
        doc_key: DocKey::File("/home/u/web/.env".into()),
        title: ".env - web - Visual Studio Code".into(),
        url: None,
        file_path: Some("/home/u/web/.env".into()),
        cwd: Some("/home/u/web".into()),
        project: None,
        range: TimeRange::new(Timestamp::from_secs(end - 60), Timestamp::from_secs(end)),
        active: Micros::from_secs(60),
        input: InputProfile::default(),
        label: ActivityLabel::Coding,
        label_confidence: 0.9,
        importance: 0.5,
        text_coverage: 0.0,
        summary: None,
        state: SegmentState::Closed,
    }
}

fn key_lines(segment: u64, lines: &[&str]) -> Write {
    Write::TextLines {
        segment: SegmentId(segment),
        lines: lines
            .iter()
            .map(|text| TextLine {
                source: TextSource::KeyFile,
                text: (*text).to_owned(),
                t: Timestamp::from_secs(10),
            })
            .collect(),
    }
}

fn open(dir: &std::path::Path) -> Writer {
    let writer = Writer::spawn(Store::open_dir(dir).unwrap()).unwrap();
    writer
        .handle()
        .send(Write::App {
            app_key: "code".into(),
            app_id: "code".into(),
            name: "Code".into(),
        })
        .unwrap();
    writer
}

#[test]
fn a_key_file_teaches_variable_names_and_a_new_value_ends_the_old_fact() {
    let dir = scratch("learn");
    let writer = open(&dir);
    let handle = writer.handle();
    for (id, end, lines) in [
        (1, 100, ["OPENAI_API_KEY=", "NVIDIA_NIM_API_KEY="]),
        (2, 200, ["OPENAI_API_KEY=<secret>", "NVIDIA_NIM_API_KEY="]),
    ] {
        let segment = env_segment(id, end);
        handle
            .send(Write::Segment(Box::new(segment.clone())))
            .unwrap();
        handle.send(key_lines(id, &lines)).unwrap();
        handle.send(Write::Learn(Box::new(segment))).unwrap();
    }
    handle.flush().unwrap();
    let reader = Store::open_dir(&dir).unwrap();
    let facts = reader
        .facts_about(&EntityName::new(EntityKind::Project, "web"), 20)
        .unwrap();
    let variables: Vec<(&str, Option<&str>)> = facts
        .iter()
        .filter(|fact| fact.predicate == "uses_env_var")
        .map(|fact| (fact.object.as_str(), fact.value.as_deref()))
        .collect();
    assert!(variables.contains(&("OPENAI_API_KEY", Some("set"))));
    assert!(variables.contains(&("NVIDIA_NIM_API_KEY", Some("empty"))));
    assert_eq!(variables.len(), 2, "the old OPENAI_API_KEY fact ended");
    assert_eq!(reader.count("entities").unwrap(), 4);
}

#[test]
fn dismissals_hide_an_action_and_a_pick_brings_it_back() {
    let dir = scratch("preferences");
    let writer = open(&dir);
    let handle = writer.handle();
    let outcome = |outcome, seconds| Write::SuggestionOutcome {
        action: "fill_keys_from_secrets".into(),
        context_key: "project:web".into(),
        outcome,
        t: Timestamp::from_secs(seconds),
    };
    handle
        .send(outcome(SuggestionOutcome::Dismissed, 10))
        .unwrap();
    handle.flush().unwrap();
    let reader = Store::open_dir(&dir).unwrap();
    let now = Timestamp::from_secs(20);
    let (_, preference) = reader.preferences_in("project:web", now).unwrap().remove(0);
    assert!(preference.hidden);
    assert!(preference.mean < 0.5);

    handle.send(outcome(SuggestionOutcome::Picked, 30)).unwrap();
    handle.send(outcome(SuggestionOutcome::Picked, 31)).unwrap();
    handle.flush().unwrap();
    let (_, preference) = reader
        .preferences_in("project:web", Timestamp::from_secs(40))
        .unwrap()
        .remove(0);
    assert!(!preference.hidden);
    assert!(preference.mean > 0.5);

    let year_later = Timestamp::from_secs(40 + 365 * 24 * 60 * 60);
    let (_, faded) = reader
        .preferences_in("project:web", year_later)
        .unwrap()
        .remove(0);
    assert!(
        (faded.mean - 0.5).abs() < 0.01,
        "a year fades it to the prior"
    );
}

#[test]
fn a_note_is_a_fact_and_actions_are_kept_by_the_second_and_forgotten() {
    let dir = scratch("note");
    let writer = open(&dir);
    let handle = writer.handle();
    let id = handle
        .note(
            "web".into(),
            "deploys from main".into(),
            Timestamp::from_secs(5),
        )
        .unwrap();
    assert!(id > 0);
    handle
        .send(Write::Action {
            row: ActionRow {
                t: Timestamp(Timestamp::from_secs(7).0 + 400_000),
                action: "run_in_terminal(cargo test)".into(),
                project: Some("web".into()),
            },
            app_key: Some("code".into()),
        })
        .unwrap();
    handle.flush().unwrap();
    let reader = Store::open_dir(&dir).unwrap();
    let notes = reader
        .facts_about(&EntityName::new(EntityKind::Project, "web"), 5)
        .unwrap();
    assert_eq!(notes[0].object, "deploys from main");
    let all = TimeRange::new(Timestamp(0), Timestamp::from_secs(100));
    let actions = reader.actions_between(all).unwrap();
    assert_eq!(actions[0].t, Timestamp::from_secs(7));
    let outcome = handle.forget(all, None).unwrap();
    assert_eq!(outcome.actions, 1);
}

#[test]
fn deletion_fences_replayed_segments_vectors_and_learned_values()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = scratch("replay");
    let writer = open(&dir);
    let handle = writer.handle();
    let vector = || Write::SegmentVector {
        segment: SegmentId(2),
        space: "demo".into(),
        bits: vec![1],
        int8: vec![2],
    };
    let send = |handle: &context_store::WriteHandle,
                id,
                end,
                line|
     -> Result<(), context_store::StoreError> {
        let segment = env_segment(id, end);
        handle.send(Write::Segment(Box::new(segment.clone())))?;
        handle.send(key_lines(id, &[line]))?;
        handle.send(Write::Learn(Box::new(segment)))
    };
    send(&handle, 1, 100, "KEPT_KEY=")?;
    send(&handle, 2, 200, "REMOVED_KEY=<secret>")?;
    handle.send(vector())?;
    handle.note(
        "web".into(),
        "keep this note".into(),
        Timestamp::from_secs(1),
    )?;
    let range = TimeRange::new(Timestamp::from_secs(140), Timestamp::from_secs(220));
    let started = std::time::Instant::now();
    let outcome = handle.forget(range, Some("code".into()))?;
    eprintln!("forget and rebuild {:?}", started.elapsed());
    assert_eq!(outcome.segments, 1);
    drop(handle);
    drop(writer);
    let db = dir.join("context.db");
    assert!(Store::open(&db, &"00".repeat(32)).is_err() || !Store::is_encrypted());
    let reader = Store::open_dir(&dir)?;
    assert_eq!(reader.deletion_revision()?, 1);
    assert_eq!(reader.resume_point()?.next_segment, 3);
    let writer = open(&dir);
    let handle = writer.handle();
    send(&handle, 2, 300, "RESURRECTED_KEY=")?;
    send(&handle, 3, 200, "LATE_KEY=")?;
    handle.send(vector())?;
    handle.flush()?;
    assert_eq!(reader.resume_point()?.next_segment, 4);
    assert!(reader.vector_bits("demo")?.is_empty());
    assert_eq!(reader.count("segments")?, 1);
    assert!(reader.search_text("REMOVED", 1)?.is_empty());
    let facts = reader.facts_about(&EntityName::new(EntityKind::Project, "web"), 100)?;
    assert!(facts.iter().any(|fact| fact.object == "KEPT_KEY"));
    assert!(facts.iter().any(|fact| fact.object == "keep this note"));
    assert!(!facts.iter().any(|fact| matches!(
        fact.object.as_str(),
        "REMOVED_KEY" | "RESURRECTED_KEY" | "LATE_KEY"
    )));
    handle.forget(range, None)?;
    assert_eq!(reader.deletion_revision()?, 2);
    reader.integrity_check()?;
    Ok(())
}
