//! Unix-domain-socket live IPC server and client between `vpaint-video` and `vpaint`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use vpaint_video_model::ClipId;

const DEFAULT_SOCKET_FILENAME: &str = "vpaint-video-session.sock";

/// JSON-line IPC messages exchanged between `vpaint-video` and `vpaint`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcMessage {
    /// Requests `vpaint` to open a timeline clip's backing document for live editing.
    OpenClipForEdit {
        session_id: String,
        clip_id: ClipId,
        document_path: String,
        source_in_ticks: i64,
        source_out_ticks: i64,
        version: u64,
    },
    /// Notifies `vpaint-video` that a `vpaint` document revision has been committed.
    DocumentCommitted {
        session_id: String,
        clip_id: ClipId,
        document_path: String,
        document_version: u64,
        dirty_start_ticks: i64,
        dirty_duration_ticks: i64,
    },
    /// Acknowledges an IPC request with acceptance state and version metadata.
    Ack {
        session_id: String,
        accepted: bool,
        current_version: u64,
        invalidated_entries: usize,
    },
    /// Liveness probe sent over the session socket.
    Ping,
    /// Liveness probe reply.
    Pong,
}

/// Returns the default socket path for live `vpaint-video` <-> `vpaint` IPC.
///
/// Uses `$XDG_RUNTIME_DIR/vpaint-video-session.sock` when `XDG_RUNTIME_DIR` is set and
/// non-empty, otherwise falls back to `std::env::temp_dir().join("vpaint-video-session.sock")`.
pub fn default_session_socket_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(DEFAULT_SOCKET_FILENAME)
}

#[cfg(unix)]
mod platform {
    use std::collections::VecDeque;
    use std::io::{BufRead, BufReader, ErrorKind, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use vpaint_video_model::{Ticks, TimeRange};

    use super::{IpcMessage, default_session_socket_path};
    use crate::playback::EngineError;
    use crate::session::SessionUpdate;

    const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(10);
    const SERVER_IO_TIMEOUT: Duration = Duration::from_millis(200);
    const CLIENT_IO_TIMEOUT: Duration = Duration::from_secs(5);

    /// Background Unix-domain-socket server collecting live `DocumentCommitted` updates.
    pub struct IpcSessionServer {
        socket_path: PathBuf,
        inbox: Arc<Mutex<VecDeque<SessionUpdate>>>,
        shutdown: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    impl IpcSessionServer {
        /// Binds a JSON-line IPC listener at `path`, removing any stale socket file first.
        pub fn bind(path: PathBuf) -> Result<Self, EngineError> {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent).map_err(|err| {
                    EngineError::Ipc(format!(
                        "failed to create socket directory '{}': {err}",
                        parent.display()
                    ))
                })?;
            }

            if let Err(err) = std::fs::remove_file(&path)
                && err.kind() != ErrorKind::NotFound
            {
                return Err(EngineError::Ipc(format!(
                    "failed to remove stale socket '{}': {err}",
                    path.display()
                )));
            }

            let listener = UnixListener::bind(&path).map_err(|err| {
                EngineError::Ipc(format!(
                    "failed to bind Unix socket '{}': {err}",
                    path.display()
                ))
            })?;
            listener.set_nonblocking(true).map_err(|err| {
                let _ = std::fs::remove_file(&path);
                EngineError::Ipc(format!(
                    "failed to configure non-blocking Unix socket '{}': {err}",
                    path.display()
                ))
            })?;

            let inbox = Arc::new(Mutex::new(VecDeque::new()));
            let shutdown = Arc::new(AtomicBool::new(false));

            let worker_inbox = Arc::clone(&inbox);
            let worker_shutdown = Arc::clone(&shutdown);
            let worker = thread::Builder::new()
                .name("vpaint-video-ipc".to_owned())
                .spawn(move || run_accept_loop(listener, worker_inbox, worker_shutdown))
                .map_err(|err| {
                    let _ = std::fs::remove_file(&path);
                    EngineError::Ipc(format!("failed to spawn IPC listener thread: {err}"))
                })?;

            Ok(Self {
                socket_path: path,
                inbox,
                shutdown,
                worker: Some(worker),
            })
        }

        /// Binds the server at [`default_session_socket_path()`].
        pub fn bind_default() -> Result<Self, EngineError> {
            Self::bind(default_session_socket_path())
        }

        /// Returns the filesystem path of the bound Unix domain socket.
        #[inline]
        pub fn socket_path(&self) -> &Path {
            &self.socket_path
        }

        /// Drains all queued [`SessionUpdate`] notifications received over IPC.
        pub fn drain_updates(&self) -> Vec<SessionUpdate> {
            let mut queue = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
            queue.drain(..).collect()
        }
    }

    impl Drop for IpcSessionServer {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::Release);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }

    fn run_accept_loop(
        listener: UnixListener,
        inbox: Arc<Mutex<VecDeque<SessionUpdate>>>,
        shutdown: Arc<AtomicBool>,
    ) {
        while !shutdown.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    handle_connection(stream, &inbox, &shutdown);
                }
                Err(err) if err.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(ACCEPT_POLL_INTERVAL);
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => {
                    continue;
                }
                Err(_) => {
                    thread::sleep(ACCEPT_POLL_INTERVAL);
                }
            }
        }
    }

    fn handle_connection(
        stream: UnixStream,
        inbox: &Arc<Mutex<VecDeque<SessionUpdate>>>,
        shutdown: &AtomicBool,
    ) {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(SERVER_IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(SERVER_IO_TIMEOUT));

        let Ok(reader_stream) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(reader_stream);
        let mut writer = stream;
        let mut line = String::new();

        while !shutdown.load(Ordering::Acquire) {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let reply = match serde_json::from_str::<IpcMessage>(trimmed) {
                        Ok(msg) => process_message(msg, inbox),
                        Err(_) => IpcMessage::Ack {
                            session_id: String::new(),
                            accepted: false,
                            current_version: 0,
                            invalidated_entries: 0,
                        },
                    };
                    if write_json_line(&mut writer, &reply).is_err() {
                        break;
                    }
                }
                Err(err)
                    if err.kind() == ErrorKind::WouldBlock
                        || err.kind() == ErrorKind::TimedOut
                        || err.kind() == ErrorKind::Interrupted =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
    }

    fn process_message(msg: IpcMessage, inbox: &Arc<Mutex<VecDeque<SessionUpdate>>>) -> IpcMessage {
        match msg {
            IpcMessage::Ping => IpcMessage::Pong,
            IpcMessage::OpenClipForEdit {
                session_id,
                version,
                ..
            } => IpcMessage::Ack {
                session_id,
                accepted: true,
                current_version: version,
                invalidated_entries: 0,
            },
            IpcMessage::DocumentCommitted {
                session_id,
                clip_id,
                document_path,
                document_version,
                dirty_start_ticks,
                dirty_duration_ticks,
            } => {
                let update = SessionUpdate {
                    session_id: session_id.clone(),
                    clip_id,
                    document_path,
                    document_version,
                    dirty_range: TimeRange::new(
                        Ticks(dirty_start_ticks),
                        Ticks(dirty_duration_ticks),
                    ),
                };
                inbox
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push_back(update);

                IpcMessage::Ack {
                    session_id,
                    accepted: true,
                    current_version: document_version,
                    invalidated_entries: 0,
                }
            }
            IpcMessage::Ack { .. } | IpcMessage::Pong => IpcMessage::Ack {
                session_id: String::new(),
                accepted: false,
                current_version: 0,
                invalidated_entries: 0,
            },
        }
    }

    fn write_json_line(writer: &mut impl Write, msg: &IpcMessage) -> Result<(), EngineError> {
        let mut encoded = serde_json::to_string(msg)
            .map_err(|err| EngineError::Ipc(format!("failed to serialize IPC message: {err}")))?;
        encoded.push('\n');
        writer
            .write_all(encoded.as_bytes())
            .and_then(|()| writer.flush())
            .map_err(|err| EngineError::Ipc(format!("failed to write IPC message: {err}")))
    }

    /// Synchronous Unix-domain-socket client for sending JSON-line IPC messages.
    pub struct IpcSessionClient;

    impl IpcSessionClient {
        /// Sends `msg` to the server listening at `socket_path` and returns its reply.
        pub fn send(socket_path: &Path, msg: &IpcMessage) -> Result<IpcMessage, EngineError> {
            let mut stream = UnixStream::connect(socket_path).map_err(|err| {
                EngineError::Ipc(format!(
                    "failed to connect to Unix socket '{}': {err}",
                    socket_path.display()
                ))
            })?;
            let _ = stream.set_read_timeout(Some(CLIENT_IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(CLIENT_IO_TIMEOUT));

            write_json_line(&mut stream, msg)?;

            let mut reader = BufReader::new(stream);
            let mut response = String::new();
            let bytes = reader
                .read_line(&mut response)
                .map_err(|err| EngineError::Ipc(format!("failed to read IPC response: {err}")))?;
            if bytes == 0 {
                return Err(EngineError::Ipc(
                    "IPC server closed connection without replying".to_owned(),
                ));
            }
            serde_json::from_str(response.trim()).map_err(|err| {
                EngineError::Ipc(format!("failed to deserialize IPC response: {err}"))
            })
        }
    }
}

#[cfg(not(unix))]
mod platform {
    use std::path::{Path, PathBuf};

    use super::{IpcMessage, default_session_socket_path};
    use crate::playback::EngineError;
    use crate::session::SessionUpdate;

    const UNAVAILABLE_MSG: &str = "Unix domain sockets are unavailable on this platform";

    /// Stub IPC server for non-Unix targets where Unix domain sockets are unavailable.
    pub struct IpcSessionServer {
        socket_path: PathBuf,
    }

    impl IpcSessionServer {
        /// Always returns [`EngineError::Ipc`] on non-Unix platforms.
        pub fn bind(_path: PathBuf) -> Result<Self, EngineError> {
            Err(EngineError::Ipc(UNAVAILABLE_MSG.to_owned()))
        }

        /// Always returns [`EngineError::Ipc`] on non-Unix platforms.
        pub fn bind_default() -> Result<Self, EngineError> {
            Self::bind(default_session_socket_path())
        }

        /// Returns the configured socket path.
        #[inline]
        pub fn socket_path(&self) -> &Path {
            &self.socket_path
        }

        /// Always returns an empty vector on non-Unix platforms.
        pub fn drain_updates(&self) -> Vec<SessionUpdate> {
            Vec::new()
        }
    }

    /// Stub IPC client for non-Unix targets where Unix domain sockets are unavailable.
    pub struct IpcSessionClient;

    impl IpcSessionClient {
        /// Always returns [`EngineError::Ipc`] on non-Unix platforms.
        pub fn send(_socket_path: &Path, _msg: &IpcMessage) -> Result<IpcMessage, EngineError> {
            Err(EngineError::Ipc(UNAVAILABLE_MSG.to_owned()))
        }
    }
}

pub use platform::{IpcSessionClient, IpcSessionServer};
