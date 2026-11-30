//! Sending a file to a terminal's machine. Once it has arrived, Rex's terminal types its path
//! as a paste, which is how a screenshot reaches a program on another machine.

use std::io::{self, Read};
use std::sync::mpsc;
use std::time::Duration;

use rex_proto::data::{BYTES_V1, DataConn, DataError, DataItem};
use serde_json::json;

use super::{AttachError, BlockRef};

const CHUNK: usize = 64 * 1024;
/// An upload the way to the server swallowed is given up after this long.
const GIVE_UP: Duration = Duration::from_secs(120);

/// Uploads `bytes` as `name` to the block's machine. Blocks; call it off the UI thread.
pub fn upload(block: &BlockRef, name: &str, bytes: &[u8]) -> Result<(), AttachError> {
    let io = |e: io::Error| AttachError::Data(DataError::Io(e));
    let t = block
        .control
        .call(
            "com.superlogical.terminal.upload_begin",
            json!({
                "session_id": block.session_id,
                "block_id": block.block_id,
                "args": {"ref": format!("upload:{}", uuid().map_err(io)?), "name": name, "size": bytes.len()},
            }),
        )
        .map_err(AttachError::Call)?;
    let ticket = t["ticket"].as_str().ok_or(AttachError::NoTicket)?;
    let mut conn = DataConn::open(&block.endpoint, ticket, BYTES_V1).map_err(AttachError::Data)?;
    let closer = conn.closer();
    let (done, waiting) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if waiting.recv_timeout(GIVE_UP) == Err(mpsc::RecvTimeoutError::Timeout) {
            closer();
        }
    });
    for chunk in bytes.chunks(CHUNK) {
        conn.send(chunk).map_err(io)?;
    }
    // An empty message ends the file.
    conn.send(&[]).map_err(io)?;
    let end = loop {
        match conn.next().map_err(io)? {
            DataItem::Bytes(_) => {}
            DataItem::Closed(1000) => break Ok(()),
            DataItem::Closed(c) => break Err(AttachError::Closed(c)),
        }
    };
    drop(done);
    end
}

/// A random (version 4) UUID.
fn uuid() -> io::Result<String> {
    let mut b = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
}

#[cfg(test)]
mod tests {
    #[test]
    fn uuids_are_version_4() {
        let (a, b) = (super::uuid().unwrap(), super::uuid().unwrap());
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(a.as_bytes()[14], b'4');
        assert!(a.chars().all(|c| c == '-' || c.is_ascii_digit() || ('a'..='f').contains(&c)));
    }
}
