//! Native messaging frames: a 4-byte length in native byte order, then that many bytes of JSON.

use std::io::{self, ErrorKind, Read};

/// The largest frame the host reads. The extension sends a few hundred bytes.
pub(crate) const MAX_FRAME_BYTES: u32 = 64 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum FrameError {
    #[error("a frame of {0} bytes is larger than {MAX_FRAME_BYTES} bytes; it was skipped")]
    TooLarge(u32),
    #[error("reading stdin: {0}")]
    Io(#[from] io::Error),
}

/// The next frame, or `None` when the browser closed stdin. A frame that is too large is read
/// to its end and dropped, so the next frame starts at the right byte.
pub(crate) fn read_frame(reader: &mut impl Read) -> Result<Option<Vec<u8>>, FrameError> {
    let mut length = [0_u8; 4];
    if !read_all_or_end(reader, &mut length)? {
        return Ok(None);
    }
    let length = u32::from_ne_bytes(length);
    if length > MAX_FRAME_BYTES {
        io::copy(&mut reader.take(u64::from(length)), &mut io::sink())?;
        return Err(FrameError::TooLarge(length));
    }
    let mut frame = vec![0_u8; length as usize];
    if !read_all_or_end(reader, &mut frame)? {
        return Ok(None);
    }
    Ok(Some(frame))
}

/// Fills `buffer`, or gives `false` when the stream ends first.
fn read_all_or_end(reader: &mut impl Read, buffer: &mut [u8]) -> io::Result<bool> {
    match reader.read_exact(buffer) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn framed(json: &[u8]) -> Vec<u8> {
        let mut bytes = u32::try_from(json.len()).unwrap().to_ne_bytes().to_vec();
        bytes.extend_from_slice(json);
        bytes
    }

    #[test]
    fn a_good_frame_is_read_and_the_end_of_stdin_stops() {
        let mut input = framed(br#"{"kind":"tab","incognito":true}"#);
        input.extend(framed(b"{}"));
        let mut reader = input.as_slice();
        assert_eq!(
            read_frame(&mut reader).unwrap().unwrap(),
            br#"{"kind":"tab","incognito":true}"#
        );
        assert_eq!(read_frame(&mut reader).unwrap().unwrap(), b"{}");
        assert!(read_frame(&mut reader).unwrap().is_none());
    }

    #[test]
    fn an_oversized_frame_is_skipped_and_the_next_one_is_read() {
        let oversized = vec![b' '; MAX_FRAME_BYTES as usize + 1];
        let mut input = framed(&oversized);
        input.extend(framed(b"{}"));
        let mut reader = input.as_slice();
        match read_frame(&mut reader) {
            Err(FrameError::TooLarge(length)) => assert_eq!(length, MAX_FRAME_BYTES + 1),
            other => panic!("expected a skipped frame, got {other:?}"),
        }
        assert_eq!(read_frame(&mut reader).unwrap().unwrap(), b"{}");
    }

    #[test]
    fn a_frame_cut_short_ends_the_stream() {
        let mut input = framed(b"{\"kind\":\"tab\"}");
        input.truncate(8);
        assert!(read_frame(&mut input.as_slice()).unwrap().is_none());
    }
}
