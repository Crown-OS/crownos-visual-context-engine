/// Splits a server-sent event stream into the `data:` payloads of its events.
#[derive(Debug, Default)]
pub(crate) struct EventReader {
    pending: Vec<u8>,
}

impl EventReader {
    /// The payloads of the events that `bytes` completes. Text after the last blank line waits
    /// for the next bytes.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(bytes);
        let mut payloads = Vec::new();
        while let Some(end) = event_end(&self.pending) {
            let event: Vec<u8> = self.pending.drain(..end.next_event).collect();
            let text = String::from_utf8_lossy(event.get(..end.event_length).unwrap_or_default());
            let data: Vec<&str> = text
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(|value| value.strip_prefix(' ').unwrap_or(value))
                .collect();
            if !data.is_empty() {
                payloads.push(data.join("\n"));
            }
        }
        payloads
    }
}

struct EventEnd {
    event_length: usize,
    next_event: usize,
}

/// Where the first event ends: at a blank line, written with `\n` or `\r\n`.
fn event_end(bytes: &[u8]) -> Option<EventEnd> {
    let lf = find(bytes, b"\n\n").map(|at| EventEnd {
        event_length: at,
        next_event: at + 2,
    });
    let crlf = find(bytes, b"\r\n\r\n").map(|at| EventEnd {
        event_length: at,
        next_event: at + 4,
    });
    match (lf, crlf) {
        (Some(lf), Some(crlf)) if crlf.event_length < lf.event_length => Some(crlf),
        (Some(lf), _) => Some(lf),
        (None, crlf) => crlf,
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_each_event_once_it_is_complete() {
        let mut reader = EventReader::default();
        assert!(reader.push(b"data: {\"a\":").is_empty());
        assert_eq!(reader.push(b"1}\n\ndata: [DONE]"), ["{\"a\":1}"]);
        assert_eq!(reader.push(b"\r\n\r\n"), ["[DONE]"]);
    }

    #[test]
    fn skips_comments_and_joins_data_lines() {
        let mut reader = EventReader::default();
        assert_eq!(
            reader.push(b": keep-alive\n\ndata: one\ndata:two\n\n"),
            ["one\ntwo"]
        );
    }
}
