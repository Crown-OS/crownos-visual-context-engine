//! `crown-context-browser`: the native messaging host of the CrownOS browser extension. The
//! browser starts it and writes frames to its stdin. The host checks each frame, keeps the state
//! of the tab that the user sees, and sends each change to crown-contextd. It writes nothing to
//! stdout and stops when stdin closes.

mod contextd;
mod frame;
mod message;
mod page_url;
mod tab_state;

use std::io::Read;

use anyhow::Result;

use crate::contextd::Contextd;
use crate::frame::{FrameError, read_frame};
use crate::message::Update;
use crate::tab_state::TabState;

fn main() -> Result<()> {
    serve(&mut std::io::stdin().lock(), &mut Contextd::default())
}

fn serve(input: &mut impl Read, contextd: &mut Contextd) -> Result<()> {
    let mut state = TabState::default();
    let mut contextd_was_reachable = true;
    loop {
        let frame = match read_frame(input) {
            Ok(Some(frame)) => frame,
            Ok(None) => return Ok(()),
            Err(error @ FrameError::TooLarge(_)) => {
                eprintln!("crown-context-browser: {error}");
                continue;
            }
            Err(FrameError::Io(error)) => return Err(error.into()),
        };
        let update = match Update::from_json(&frame) {
            Ok(update) => update,
            Err(error) => {
                eprintln!("crown-context-browser: message refused: {error}");
                continue;
            }
        };
        let Some(report) = state.apply(update) else {
            continue;
        };
        let sent = contextd.send(&report);
        if let Err(error) = &sent
            && contextd_was_reachable
        {
            eprintln!("crown-context-browser: contextd did not take the report: {error}");
        }
        contextd_was_reachable = sent.is_ok();
    }
}
