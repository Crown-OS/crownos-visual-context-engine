#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use context_core::{
    ActivityLabel, DocKey, InputProfile, Micros, Observation, ObservationKind, Segment, SegmentId,
    SegmentState, SessionState, TextSource, TimeRange, Timestamp,
};
use context_store::{Store, TextLine, Write, Writer};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("context-store-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn segment(id: u64, start: i64, end: i64) -> Segment {
    Segment {
        id: SegmentId(id),
        episode: None,
        app_key: "code-oss".into(),
        doc_key: DocKey::File("/home/u/crownpositor/src/main.rs".into()),
        title: "main.rs — crownpositor".into(),
        url: None,
        file_path: Some("/home/u/crownpositor/src/main.rs".into()),
        cwd: None,
        project: None,
        range: TimeRange::new(Timestamp::from_secs(start), Timestamp::from_secs(end)),
        active: Micros::from_secs(end - start),
        input: InputProfile::default(),
        label: ActivityLabel::Coding,
        label_confidence: 0.9,
        importance: 0.5,
        text_coverage: 0.0,
        summary: None,
        state: SegmentState::Closed,
    }
}

fn seed(writer: &Writer) {
    let handle = writer.handle();
    handle
        .send(Write::App {
            app_key: "code-oss".into(),
            app_id: "code-oss".into(),
            name: "Code - OSS".into(),
        })
        .unwrap();
    handle
        .send(Write::Segment(Box::new(segment(1, 100, 700))))
        .unwrap();
    handle
        .send(Write::Segment(Box::new(segment(2, 800, 1_400))))
        .unwrap();
    handle
        .send(Write::TextLines {
            segment: SegmentId(1),
            lines: vec![
                TextLine {
                    source: TextSource::Accessibility,
                    text: "fn damage_tracker(output: &Output)".into(),
                    t: Timestamp::from_secs(120),
                },
                TextLine {
                    source: TextSource::Ocr,
                    text: "let elements = render_elements(&space);".into(),
                    t: Timestamp::from_secs(130),
                },
            ],
        })
        .unwrap();
    handle
        .send(Write::Event {
            observation: Observation::new(
                Timestamp::from_secs(100),
                ObservationKind::Session(SessionState::Active),
            ),
            app_key: None,
            t_end: Timestamp::from_secs(100),
        })
        .unwrap();
    handle.flush().unwrap();
}

#[test]
fn rows_come_back_and_text_is_searchable() {
    let dir = scratch("roundtrip");
    let writer = Writer::spawn(Store::open_dir(&dir).unwrap()).unwrap();
    seed(&writer);
    let reader = Store::open_dir(&dir).unwrap();
    let segments = reader
        .segments_between(
            TimeRange::new(Timestamp(0), Timestamp::from_secs(10_000)),
            None,
            0.0,
        )
        .unwrap();
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0].segment, segment(1, 100, 700));
    let hits = reader.search_text("damage tracker", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].segment_id, SegmentId(1));
    assert!(hits[0].snippet.contains("«damage»"));
    assert_eq!(reader.search_locators("crownpositor", 10).unwrap().len(), 2);
    assert!(
        reader
            .search_text("\"); DROP TABLE segments; --", 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(reader.count("events").unwrap(), 1);
    drop(writer);
}

#[test]
fn forgetting_a_range_cascades() {
    let dir = scratch("forget");
    let writer = Writer::spawn(Store::open_dir(&dir).unwrap()).unwrap();
    seed(&writer);
    let outcome = writer
        .handle()
        .forget(
            TimeRange::new(Timestamp::from_secs(0), Timestamp::from_secs(750)),
            None,
        )
        .unwrap();
    assert_eq!(outcome.segments, 1);
    assert_eq!(outcome.text_lines, 2);
    assert_eq!(outcome.events, 1);
    let reader = Store::open_dir(&dir).unwrap();
    assert_eq!(reader.count("segments").unwrap(), 1);
    assert_eq!(reader.count("text_lines").unwrap(), 0);
    assert!(reader.search_text("damage", 10).unwrap().is_empty());
    reader.integrity_check().unwrap();
}

#[test]
fn an_uncommitted_transaction_leaves_nothing_behind() {
    let dir = scratch("crash");
    {
        let writer = Writer::spawn(Store::open_dir(&dir).unwrap()).unwrap();
        seed(&writer);
    }
    {
        let mut store = Store::open_dir(&dir).unwrap();
        let connection = store.connection();
        connection.execute_batch("BEGIN IMMEDIATE").unwrap();
        connection
            .execute(
                "INSERT INTO events(kind, t_start, t_end, payload) VALUES ('crash', 1, 1, '{}')",
                [],
            )
            .unwrap();
        let _ = &mut store;
    }
    let reader = Store::open_dir(&dir).unwrap();
    reader.integrity_check().unwrap();
    assert_eq!(reader.count("events").unwrap(), 1);
    assert_eq!(reader.count("segments").unwrap(), 2);
}

#[test]
fn the_database_needs_its_key() {
    let dir = scratch("key");
    {
        let writer = Writer::spawn(Store::open_dir(&dir).unwrap()).unwrap();
        seed(&writer);
    }
    let wrong = Store::open(&dir.join("context.db"), &"00".repeat(32));
    if Store::is_encrypted() {
        assert!(wrong.is_err());
    } else {
        assert!(wrong.is_ok());
    }
    assert!(Store::open_dir(&dir).is_ok());
    let bytes = std::fs::read(dir.join("context.db")).unwrap();
    let has_plaintext = bytes
        .windows(9)
        .any(|window| window == &b"crownpositor"[..9]);
    assert_eq!(has_plaintext, !Store::is_encrypted());
}

#[test]
fn a_restart_continues_after_the_stored_ids_and_closes_open_segments() {
    let dir = scratch("resume");
    let writer = Writer::spawn(Store::open_dir(&dir).unwrap()).unwrap();
    seed(&writer);
    let mut left_open = segment(3, 1_500, 1_600);
    left_open.state = SegmentState::Open;
    writer
        .handle()
        .send(Write::Segment(Box::new(left_open)))
        .unwrap();
    writer.handle().flush().unwrap();
    let reader = Store::open_dir(&dir).unwrap();
    let point = reader.resume_point().unwrap();
    assert_eq!(point.next_segment, 4);
    assert_eq!(point.next_episode, 1);
    let third = reader.segment(SegmentId(3)).unwrap().unwrap();
    assert_eq!(third.segment.state, SegmentState::Closed);
}

#[test]
fn forgetting_an_unknown_app_removes_nothing() {
    let dir = scratch("forget-unknown");
    let writer = Writer::spawn(Store::open_dir(&dir).unwrap()).unwrap();
    seed(&writer);
    let outcome = writer
        .handle()
        .forget(
            TimeRange::new(Timestamp(0), Timestamp::from_secs(10_000)),
            Some("org.example.Unknown".into()),
        )
        .unwrap();
    assert_eq!(outcome, context_store::ForgetOutcome::default());
    let reader = Store::open_dir(&dir).unwrap();
    assert_eq!(reader.count("segments").unwrap(), 2);
    assert_eq!(reader.count("text_lines").unwrap(), 2);
    assert_eq!(reader.count("events").unwrap(), 1);
}

#[test]
fn failed_delete_restores_text_and_search_index() -> Result<(), Box<dyn std::error::Error>> {
    let dir = scratch("rollback");
    let store = Store::open_dir(&dir)?;
    let synchronous: i64 = store
        .connection()
        .query_row("PRAGMA synchronous", [], |row| row.get(0))?;
    assert_eq!(synchronous, 2);
    store.connection().execute_batch("CREATE TRIGGER fail_delete BEFORE DELETE ON segments BEGIN SELECT RAISE(ABORT,'injected'); END;")?;
    let writer = Writer::spawn(store)?;
    seed(&writer);
    let range = TimeRange::new(Timestamp::from_secs(0), Timestamp::from_secs(750));
    let result = writer.handle().forget(range, None);
    assert!(
        matches!(result, Err(context_store::StoreError::Forget(reason)) if reason.contains("injected"))
    );
    drop(writer);
    let reader = Store::open_dir(&dir)?;
    assert_eq!(reader.count("segments")?, 2);
    assert_eq!(reader.count("text_lines")?, 2);
    assert!(!reader.search_text("damage", 10)?.is_empty());
    reader.integrity_check()?;
    Ok(())
}

#[test]
fn missing_key_never_creates_a_replacement() -> Result<(), Box<dyn std::error::Error>> {
    let dir = scratch("missing");
    drop(Store::open_dir(&dir)?);
    let key = dir.join(context_store::KEY_FILE);
    std::fs::remove_file(&key)?;
    let db = dir.join(context_store::DATABASE_FILE);
    let before = std::fs::read(&db)?;
    assert!(matches!(
        Store::open_dir(&dir),
        Err(context_store::StoreError::Key(
            context_store::KeyError::Missing
        ))
    ));
    assert!(!key.exists());
    assert!(Store::open(&db, "").is_err());
    assert_eq!(before, std::fs::read(db)?);
    Ok(())
}

#[test]
#[ignore = "isolated encrypted deletion benchmark"]
fn delete_batches() -> Result<(), Box<dyn std::error::Error>> {
    for rows in [0, 1, 999, 1000, 10000, 100000, 1_000_000] {
        let dir = scratch(&format!("delete-{rows}"));
        let store = Store::open_dir(&dir)?;
        store.connection().execute("WITH RECURSIVE ids(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM ids WHERE i < ?1)
            INSERT INTO events(kind,t_start,t_end,payload) SELECT 'test',1,2,'{}' FROM ids WHERE i <= ?1",[i64::try_from(rows)?])?;
        let writer = Writer::spawn(store)?;
        let range = TimeRange::new(Timestamp(0), Timestamp(3));
        let start = std::time::Instant::now();
        let removed = writer.handle().forget(range, None)?;
        eprintln!("{rows} events in {:?}", start.elapsed());
        assert_eq!(removed.events, rows);
        assert_eq!(writer.handle().forget(range, None)?.events, 0);
        drop(writer);
        let reopened = Store::open_dir(&dir)?;
        reopened.integrity_check()?;
        assert_eq!(reopened.count("events")?, 0);
    }
    Ok(())
}

#[test]
fn process_death_before_commit_preserves_previous_batch() -> Result<(), Box<dyn std::error::Error>>
{
    const CHILD_DIR: &str = "CONTEXT_STORE_CRASH_TEST_CHILD";
    if let Some(dir) = std::env::var_os(CHILD_DIR) {
        let store = Store::open_dir(std::path::Path::new(&dir))?;
        store
            .connection()
            .execute_batch("BEGIN IMMEDIATE; DELETE FROM events;")?;
        std::process::exit(71);
    }
    let dir = scratch("process-death");
    let writer = Writer::spawn(Store::open_dir(&dir)?)?;
    seed(&writer);
    drop(writer);
    let status = std::process::Command::new(std::env::current_exe()?)
        .env(CHILD_DIR, &dir)
        .args([
            "--exact",
            "process_death_before_commit_preserves_previous_batch",
        ])
        .status()?;
    assert_eq!(status.code(), Some(71));
    let reader = Store::open_dir(&dir)?;
    reader.integrity_check()?;
    assert_eq!(reader.count("events")?, 1);
    Ok(())
}

#[test]
fn scope_precedes_limit_and_duplicate_lines_share_one_hit() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = scratch("scoped");
    let writer = Writer::spawn(Store::open_dir(&dir)?)?;
    seed(&writer);
    for (id, t, count) in [(1, 150, 1000), (2, 801, 1)] {
        writer.handle().send(Write::TextLines {
            segment: SegmentId(id),
            lines: (0..count)
                .map(|index| TextLine {
                    source: TextSource::Ocr,
                    text: format!("branch {index} on segment {id}"),
                    t: Timestamp::from_secs(t),
                })
                .collect(),
        })?;
    }
    writer.handle().flush()?;
    let reader = Store::open_dir(&dir)?;
    let range = Some(TimeRange::new(
        Timestamp::from_secs(800),
        Timestamp::from_secs(802),
    ));
    assert_eq!(reader.search_text("branch", 2)?.len(), 2);
    let mut samples = Vec::new();
    for _ in 0..100 {
        let start = std::time::Instant::now();
        let hits = reader.search_text_in("branch", 1, range, Some("code-oss"))?;
        samples.push(start.elapsed());
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].segment_id, SegmentId(2));
        assert_eq!(hits[0].observed, Timestamp::from_secs(801));
        assert_eq!(hits[0].source, "ocr");
    }
    samples.sort_unstable();
    eprintln!("scoped search p50 {:?} p95 {:?}", samples[50], samples[95]);
    assert!(
        reader
            .search_text_in("branch", 1, range, Some("other"))?
            .is_empty()
    );
    assert_eq!(
        reader.search_locators_in("main", 1, range, None)?,
        [SegmentId(2)]
    );
    Ok(())
}

#[test]
fn owner_shutdown_commits_even_with_a_live_sender() -> Result<(), Box<dyn std::error::Error>> {
    let dir = scratch("shutdown");
    let writer = Writer::spawn(Store::open_dir(&dir)?)?;
    let sender = writer.handle();
    sender.send(Write::WorkingMemory {
        snapshot: vec![1],
        t: Timestamp(5),
    })?;
    let start = std::time::Instant::now();
    drop(writer);
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    assert!(sender.flush().is_err());
    let store = Store::open_dir(&dir)?;
    assert_eq!(store.load_working_memory()?, Some((vec![1], Timestamp(5))));
    Ok(())
}

#[test]
fn terminal_history_keeps_conflicts_until_forget() -> Result<(), Box<dyn std::error::Error>> {
    let dir = scratch("branches");
    let writer = Writer::spawn(Store::open_dir(&dir)?)?;
    seed(&writer);
    let reader = Store::open_dir(&dir)?;
    reader.connection().execute(
        "UPDATE apps SET app_id='org.kde.konsole' WHERE app_key='code-oss'",
        [],
    )?;
    let writes = writer.handle();
    let range = TimeRange::new(Timestamp::from_secs(150), Timestamp::from_secs(200));
    for (time, text, source) in [
        (149, "On branch old", TextSource::Accessibility),
        (150, "On branch main", TextSource::Accessibility),
        (151, "On branch fake", TextSource::Ocr),
        (199, "On branch next", TextSource::Accessibility),
        (200, "On branch future", TextSource::Accessibility),
    ] {
        writes.send(Write::TextLines {
            segment: SegmentId(1),
            lines: vec![TextLine {
                source,
                text: text.into(),
                t: Timestamp::from_secs(time),
            }],
        })?;
    }
    writes.flush()?;
    let start = std::time::Instant::now();
    for _ in 0..200 {
        let rows = reader
            .branch_history("org.kde.konsole", range)?
            .ok_or("ambiguous")?;
        assert_eq!(
            rows.iter().map(|r| r.branch.as_deref()).collect::<Vec<_>>(),
            [Some("next"), Some("main")]
        );
    }
    eprintln!("200 branch queries {:?}", start.elapsed());
    assert_eq!(reader.branch_history("kitty", range)?, Some(vec![]));
    writes.forget(range, None)?;
    assert_eq!(
        reader.branch_history("org.kde.konsole", range)?,
        Some(vec![])
    );
    Ok(())
}
