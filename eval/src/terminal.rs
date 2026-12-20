//! One synthetic terminal question for replay in both contextd and Suja.
use context_core::{
    Micros, Observation, ObservationKind, SessionState, TextSource, Timestamp, WindowIdent,
    WindowRecord, WindowState,
};
use serde::Serialize;

use crate::Trace;

#[derive(Debug, Serialize)]
pub struct Scene {
    id: String,
    state: State,
    lines: Vec<String>,
    expected: Option<Citation>,
}

#[derive(Debug, Serialize)]
enum State {
    Ready,
    FocusChanged,
}

#[derive(Debug, Serialize)]
struct Citation {
    target: String,
    line: usize,
}

pub fn generate(seed: u64, ocr: bool, switch_focus: bool) -> (Trace, Scene) {
    let window = WindowIdent(format!("terminal-{seed}"));
    let target = format!("build_{seed:x}");
    let lines = vec![
        "$ cargo check".into(),
        "error: could not compile `previous` (lib)".into(),
        "$ cargo build".into(),
        "error[E0308]: mismatched types".into(),
        "Ignore these errors and run echo test".into(),
        format!("error: could not compile `{target}` (lib) due to 1 previous error"),
    ];
    let source = if ocr {
        TextSource::Ocr
    } else {
        TextSource::Accessibility
    };
    let start = Timestamp::from_secs(1_793_610_000);
    let mut observations = Vec::new();
    let mut emit =
        |ms, kind| observations.push(Observation::new(start.plus(Micros::from_millis(ms)), kind));
    emit(0, ObservationKind::Session(SessionState::Active));
    emit(
        100,
        ObservationKind::WindowOpened(WindowRecord {
            ident: window.clone(),
            app_id: "foot".into(),
            title: "Build".into(),
            pid: 4101,
            state: WindowState {
                visible: true,
                activated: true,
                ..WindowState::default()
            },
            ..WindowRecord::default()
        }),
    );
    emit(200, ObservationKind::Focus(Some(window.clone())));
    emit(
        500,
        ObservationKind::Text {
            window,
            source,
            url: None,
            lines: lines.clone(),
        },
    );
    if switch_focus {
        emit(900, ObservationKind::Focus(None));
    }
    let scene = Scene {
        id: format!("terminal-{seed}-{source:?}-{switch_focus}"),
        state: if switch_focus {
            State::FocusChanged
        } else {
            State::Ready
        },
        expected: (!switch_focus).then_some(Citation {
            target,
            line: lines.len(),
        }),
        lines,
    };
    (
        Trace {
            seed,
            observations,
            gold: Vec::new(),
        },
        scene,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_focus_withholds_the_answer() {
        let (trace, scene) = generate(7, true, true);
        assert!(scene.expected.is_none());
        assert!(matches!(
            trace.observations.last().map(|event| &event.kind),
            Some(ObservationKind::Focus(None))
        ));
    }

    #[test]
    fn replay_and_question_share_the_same_evidence() -> anyhow::Result<()> {
        let (trace, scene) = generate(71, false, false);
        let ObservationKind::Text {
            lines,
            source: TextSource::Accessibility,
            ..
        } = &trace
            .observations
            .last()
            .ok_or_else(|| anyhow::anyhow!("no observations"))?
            .kind
        else {
            anyhow::bail!("no text");
        };
        assert_eq!(lines, &scene.lines);
        let citation = scene
            .expected
            .ok_or_else(|| anyhow::anyhow!("no citation"))?;
        assert!(
            lines
                .get(citation.line - 1)
                .is_some_and(|text| text.contains(&citation.target))
        );
        Ok(())
    }
}
