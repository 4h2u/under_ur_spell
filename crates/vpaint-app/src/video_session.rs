//! Lightweight Unix-domain-socket client for live "Edit in vpaint" round-tripping
//! with `vpaint-video`.
//!
//! Deliberately avoids depending on any `vpaint-video-*` crate so `vpaint-app`
//! stays lean and cross-compiles cleanly on Windows.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[cfg(unix)]
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
const IPC_IO_TIMEOUT: Duration = Duration::from_secs(2);

/// Connection parameters for a live editing session launched by `vpaint-video`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VideoSessionLink {
    pub(crate) socket_path: PathBuf,
    pub(crate) session_id: String,
    pub(crate) clip_index: u32,
    pub(crate) clip_generation: u32,
    pub(crate) document_version: u64,
    pub(crate) dirty_start_ticks: i64,
    pub(crate) dirty_duration_ticks: i64,
}

#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Serialize)]
struct ClipIdWire {
    index: u32,
    generation: u32,
}

#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum CommitMessageWire<'a> {
    DocumentCommitted {
        session_id: &'a str,
        clip_id: ClipIdWire,
        document_path: String,
        document_version: u64,
        dirty_start_ticks: i64,
        dirty_duration_ticks: i64,
    },
}

#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ReplyMessageWire {
    Ack {
        #[allow(dead_code)]
        session_id: String,
        accepted: bool,
        current_version: u64,
        invalidated_entries: usize,
    },
}

/// Parses a clip identifier formatted as `"index:generation"` (e.g. `"3:1"`).
pub(crate) fn parse_clip_id(s: &str) -> Option<(u32, u32)> {
    let (index_str, generation_str) = s.split_once(':')?;
    if index_str.is_empty()
        || generation_str.is_empty()
        || !index_str.bytes().all(|b| b.is_ascii_digit())
        || !generation_str.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let index = index_str.parse::<u32>().ok()?;
    let generation = generation_str.parse::<u32>().ok()?;
    Some((index, generation))
}

impl VideoSessionLink {
    pub(crate) fn new(
        socket_path: PathBuf,
        session_id: String,
        clip_index: u32,
        clip_generation: u32,
    ) -> Self {
        Self {
            socket_path,
            session_id,
            clip_index,
            clip_generation,
            document_version: 0,
            dirty_start_ticks: 0,
            dirty_duration_ticks: 0,
        }
    }

    /// Formats the JSON wire payload matching `vpaint_video_engine::IpcMessage::DocumentCommitted`.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) fn format_commit_json(&self, document_path: &Path) -> String {
        let message = CommitMessageWire::DocumentCommitted {
            session_id: &self.session_id,
            clip_id: ClipIdWire {
                index: self.clip_index,
                generation: self.clip_generation,
            },
            document_path: document_path.to_string_lossy().into_owned(),
            document_version: self.document_version,
            dirty_start_ticks: self.dirty_start_ticks,
            dirty_duration_ticks: self.dirty_duration_ticks,
        };
        serde_json::to_string(&message).expect("serializing DocumentCommitted cannot fail")
    }

    /// Increments `document_version` and notifies `vpaint-video` of a committed save.
    pub(crate) fn notify_document_committed(
        &mut self,
        document_path: &Path,
    ) -> Result<String, String> {
        self.document_version = self.document_version.saturating_add(1);
        self.send_commit(document_path)
    }

    #[cfg(unix)]
    fn send_commit(&self, document_path: &Path) -> Result<String, String> {
        let mut stream = UnixStream::connect(&self.socket_path).map_err(|err| {
            format!(
                "could not connect to '{}': {err}",
                self.socket_path.display()
            )
        })?;
        let _ = stream.set_read_timeout(Some(IPC_IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IPC_IO_TIMEOUT));

        let mut payload = self.format_commit_json(document_path);
        payload.push('\n');
        stream
            .write_all(payload.as_bytes())
            .and_then(|()| stream.flush())
            .map_err(|err| format!("failed to send commit notification: {err}"))?;

        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|err| format!("failed to read acknowledgement: {err}"))?;
        if bytes == 0 {
            return Err("vpaint-video closed the socket without replying".to_owned());
        }

        let ReplyMessageWire::Ack {
            accepted,
            current_version,
            invalidated_entries,
            ..
        } = serde_json::from_str::<ReplyMessageWire>(line.trim())
            .map_err(|err| format!("invalid acknowledgement JSON: {err}"))?;

        if !accepted {
            return Err(format!(
                "commit rejected by vpaint-video (server at v{current_version})"
            ));
        }

        if invalidated_entries > 0 {
            Ok(format!(
                "Synced v{current_version} to vpaint-video ({invalidated_entries} cache entries invalidated)"
            ))
        } else {
            Ok(format!("Synced v{current_version} to vpaint-video"))
        }
    }

    #[cfg(not(unix))]
    fn send_commit(&self, _document_path: &Path) -> Result<String, String> {
        Err("Video session IPC requires Unix domain sockets.".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_clip_id_valid_and_invalid() {
        assert_eq!(parse_clip_id("0:0"), Some((0, 0)));
        assert_eq!(parse_clip_id("3:1"), Some((3, 1)));
        assert_eq!(parse_clip_id("4294967295:7"), Some((u32::MAX, 7)));

        for invalid in [
            "",
            ":",
            "3",
            "3:",
            ":1",
            "3:1:2",
            "a:1",
            "3:b",
            "-1:2",
            "1:-2",
            "+1:2",
            " 1:2",
            "1:2 ",
            "4294967296:0",
            "0:4294967296",
        ] {
            assert_eq!(
                parse_clip_id(invalid),
                None,
                "expected None for {invalid:?}"
            );
        }
    }

    #[test]
    fn commit_json_matches_engine_wire_format() {
        let mut link = VideoSessionLink::new(
            PathBuf::from("/tmp/vpaint-test.sock"),
            "session-\"alpha\"".to_owned(),
            3,
            1,
        );
        link.document_version = 5;
        link.dirty_start_ticks = 120;
        link.dirty_duration_ticks = 240;

        let path = Path::new(r#"C:\clips\frame "01" — café.vpaint"#);
        let raw = link.format_commit_json(path);
        assert!(
            !raw.contains('\n'),
            "wire message must be a single JSON line"
        );

        let value: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
        assert_eq!(value["type"], "document_committed");
        assert_eq!(value["session_id"], "session-\"alpha\"");
        assert_eq!(value["clip_id"]["index"], 3);
        assert_eq!(value["clip_id"]["generation"], 1);
        assert_eq!(
            value["document_path"],
            r#"C:\clips\frame "01" — café.vpaint"#
        );
        assert_eq!(value["document_version"], 5);
        assert_eq!(value["dirty_start_ticks"], 120);
        assert_eq!(value["dirty_duration_ticks"], 240);

        let obj = value.as_object().expect("object");
        assert_eq!(obj.len(), 7);
        assert_eq!(
            value["clip_id"].as_object().expect("clip_id object").len(),
            2
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_loopback_commit_receives_ack() {
        use std::os::unix::net::UnixListener;
        use std::thread;

        let socket_path = std::env::temp_dir().join(format!(
            "vpaint-app-video-session-test-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _ = std::fs::remove_file(&socket_path);
        let listener = UnixListener::bind(&socket_path).expect("bind test socket");

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            let n = reader.read_line(&mut line).expect("read request");
            assert!(n > 0);
            let received: serde_json::Value =
                serde_json::from_str(line.trim()).expect("valid request JSON");

            let ack = serde_json::json!({
                "type": "ack",
                "session_id": received["session_id"],
                "accepted": true,
                "current_version": received["document_version"],
                "invalidated_entries": 2,
            });
            let mut reply = serde_json::to_string(&ack).expect("serialize ack");
            reply.push('\n');
            stream.write_all(reply.as_bytes()).expect("write ack");
            stream.flush().expect("flush ack");
            received
        });

        let mut link = VideoSessionLink::new(socket_path.clone(), "sess-42".to_owned(), 7, 2);
        let doc_path = Path::new("/tmp/shot_007.vpaint");
        let status = link
            .notify_document_committed(doc_path)
            .expect("loopback commit should succeed");
        assert_eq!(link.document_version, 1);
        assert!(
            status.contains("Synced v1 to vpaint-video"),
            "got: {status}"
        );
        assert!(
            status.contains("2 cache entries invalidated"),
            "got: {status}"
        );

        let received = server.join().expect("server thread");
        let _ = std::fs::remove_file(&socket_path);

        assert_eq!(received["type"], "document_committed");
        assert_eq!(received["session_id"], "sess-42");
        assert_eq!(received["clip_id"]["index"], 7);
        assert_eq!(received["clip_id"]["generation"], 2);
        assert_eq!(received["document_path"], "/tmp/shot_007.vpaint");
        assert_eq!(received["document_version"], 1);
        assert_eq!(received["dirty_start_ticks"], 0);
        assert_eq!(received["dirty_duration_ticks"], 0);
    }
}
