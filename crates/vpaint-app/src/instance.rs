//! Single instance: accepts NUL-separated path arguments from further
//! instances; the first instance opens them in tabs.
//!
//! - On Unix: a Unix domain socket at `$XDG_RUNTIME_DIR/vpaint.sock` (or
//!   `/tmp/vpaint-<uid>.sock`). Stale sockets are detected and replaced.
//! - On Windows (and other non-Unix platforms): a loopback `TcpListener` on
//!   `127.0.0.1` whose bound port and session token are recorded in
//!   `%LOCALAPPDATA%\vpaint\instance.port` (or `%TEMP%\vpaint-instance.port`).
//!
//! Errors are never fatal: without IPC the app simply continues normally.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};

const MAX_INSTANCE_MESSAGE_BYTES: u64 = 1024 * 1024;

/// Result of the single-instance attempt.
pub(crate) enum InstanceAcquire {
    /// First instance: listener with a receiver for path batches.
    Primary(InstanceListener),
    /// Second instance: arguments were sent to the first.
    Secondary,
    /// No socket possible: continue as a single instance without forwarding.
    Unavailable,
}

/// Listener thread plus the receiver of forwarded paths.
pub(crate) struct InstanceListener {
    receiver: mpsc::Receiver<Vec<PathBuf>>,
    socket_path: PathBuf,
}

impl InstanceListener {
    pub(crate) fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Splits the listener into the receiver and the socket path.
    pub(crate) fn into_parts(self) -> (mpsc::Receiver<Vec<PathBuf>>, PathBuf) {
        (self.receiver, self.socket_path)
    }
}

/// NUL-separated message built from paths.
pub(crate) fn encode_message(paths: &[PathBuf]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for path in paths {
        bytes.extend_from_slice(path.to_string_lossy().as_bytes());
        bytes.push(0);
    }
    bytes
}

/// NUL-separated message to paths (empty entries are dropped).
pub(crate) fn decode_message(bytes: &[u8]) -> Vec<PathBuf> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| PathBuf::from(String::from_utf8_lossy(part).into_owned()))
        .collect()
}

// ---------------------------------------------------------------------------
// Unix implementation (Unix domain socket)
// ---------------------------------------------------------------------------

/// Current UID from `/proc/self/status` (Linux; None if unreadable).
#[cfg(unix)]
pub(crate) fn current_uid() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        let rest = line.strip_prefix("Uid:")?;
        rest.split_whitespace().next()?.parse::<u32>().ok()
    })
}

/// Socket path; `runtime`/`uid` are passed explicitly for tests.
#[cfg(unix)]
pub(crate) fn socket_path_in(runtime: Option<&Path>, uid: Option<u32>) -> PathBuf {
    match runtime {
        Some(dir) => dir.join("vpaint.sock"),
        None => {
            let uid = uid
                .map(|uid| uid.to_string())
                .unwrap_or_else(|| std::process::id().to_string());
            PathBuf::from("/tmp").join(format!("vpaint-{uid}.sock"))
        }
    }
}

/// Default socket path of the running instance.
#[cfg(unix)]
pub(crate) fn socket_path() -> PathBuf {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    socket_path_in(runtime.as_deref(), current_uid())
}

/// Sends paths to an already running instance.
#[cfg(unix)]
pub(crate) fn send_to_primary(socket: &Path, paths: &[PathBuf]) -> std::io::Result<()> {
    let mut stream = UnixStream::connect(socket)?;
    stream.write_all(&encode_message(paths))?;
    stream.flush()
}

/// Binds the socket with restrictive permissions (0600).
#[cfg(unix)]
pub(crate) fn bind_listener(socket: &Path) -> std::io::Result<UnixListener> {
    if let Some(parent) = socket.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let listener = UnixListener::bind(socket)?;
    if let Err(error) = std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600)) {
        drop(listener);
        let _ = std::fs::remove_file(socket);
        return Err(error);
    }
    Ok(listener)
}

/// Starts the listener thread for a bound socket.
#[cfg(unix)]
pub(crate) fn spawn_listener(listener: UnixListener, socket: PathBuf) -> InstanceListener {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("vpaint-instance-listener".to_owned())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut bytes = Vec::new();
                if stream
                    .take(MAX_INSTANCE_MESSAGE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .is_err()
                    || bytes.len() > MAX_INSTANCE_MESSAGE_BYTES as usize
                {
                    continue;
                }
                let paths = decode_message(&bytes);
                if !paths.is_empty() && sender.send(paths).is_err() {
                    break;
                }
            }
        })
        .ok();
    InstanceListener {
        receiver,
        socket_path: socket,
    }
}

/// Tries single-instance; sends `paths` when another instance is running.
#[cfg(unix)]
pub(crate) fn acquire(paths: &[PathBuf]) -> InstanceAcquire {
    let socket = socket_path();
    match bind_listener(&socket) {
        Ok(listener) => InstanceAcquire::Primary(spawn_listener(listener, socket)),
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            if send_to_primary(&socket, paths).is_ok() {
                return InstanceAcquire::Secondary;
            }
            // Stale socket: only remove if it is actually a Unix socket (never follow symlinks or delete regular files).
            use std::os::unix::fs::FileTypeExt;
            if std::fs::symlink_metadata(&socket)
                .map(|m| m.file_type().is_socket())
                .unwrap_or(false)
            {
                let _ = std::fs::remove_file(&socket);
            }
            match bind_listener(&socket) {
                Ok(listener) => InstanceAcquire::Primary(spawn_listener(listener, socket)),
                Err(err) => {
                    log::warn!("Single instance disabled ({}): {err}", socket.display());
                    InstanceAcquire::Unavailable
                }
            }
        }
        Err(err) => {
            log::warn!("Single instance disabled ({}): {err}", socket.display());
            InstanceAcquire::Unavailable
        }
    }
}

// ---------------------------------------------------------------------------
// Non-Unix implementation (Windows: loopback TCP + port/token file)
// ---------------------------------------------------------------------------

#[cfg(not(unix))]
fn port_file_path() -> PathBuf {
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA")
        && !local_app_data.is_empty()
    {
        return PathBuf::from(local_app_data)
            .join("vpaint")
            .join("instance.port");
    }
    std::env::temp_dir().join("vpaint-instance.port")
}

#[cfg(not(unix))]
fn generate_token() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}-{:x}", std::process::id(), nanos)
}

#[cfg(not(unix))]
fn read_port_file(path: &Path) -> Option<(u16, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse::<u16>().ok()?;
    let token = lines.next()?.trim().to_owned();
    if token.is_empty() {
        return None;
    }
    Some((port, token))
}

#[cfg(not(unix))]
fn send_to_tcp_primary(port: u16, token: &str, paths: &[PathBuf]) -> std::io::Result<()> {
    use std::net::{Ipv4Addr, SocketAddr, TcpStream};
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500))?;
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
    stream.write_all(token.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.write_all(&encode_message(paths))?;
    stream.flush()
}

#[cfg(not(unix))]
pub(crate) fn acquire(paths: &[PathBuf]) -> InstanceAcquire {
    use std::net::{Ipv4Addr, SocketAddr, TcpListener};

    let port_file = port_file_path();
    if let Some((port, token)) = read_port_file(&port_file) {
        if send_to_tcp_primary(port, &token, paths).is_ok() {
            return InstanceAcquire::Secondary;
        }
        // Stale port file from a previous crash: remove and rebind.
        let _ = std::fs::remove_file(&port_file);
    }

    if let Some(parent) = port_file.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }

    let listener = match TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))) {
        Ok(listener) => listener,
        Err(err) => {
            log::warn!("Single instance disabled ({}): {err}", port_file.display());
            return InstanceAcquire::Unavailable;
        }
    };
    let Ok(addr) = listener.local_addr() else {
        return InstanceAcquire::Unavailable;
    };
    let token = generate_token();
    let payload = format!("{}\n{token}\n", addr.port());
    if let Err(err) = std::fs::write(&port_file, payload) {
        log::warn!("Single instance disabled ({}): {err}", port_file.display());
        return InstanceAcquire::Unavailable;
    }

    let (sender, receiver) = mpsc::channel();
    let expected_prefix = format!("{token}\n");
    std::thread::Builder::new()
        .name("vpaint-instance-listener".to_owned())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    continue;
                };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                let mut bytes = Vec::new();
                if stream
                    .take(MAX_INSTANCE_MESSAGE_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .is_err()
                    || bytes.len() > MAX_INSTANCE_MESSAGE_BYTES as usize
                {
                    continue;
                }
                let Some(rest) = bytes.strip_prefix(expected_prefix.as_bytes()) else {
                    continue;
                };
                let paths = decode_message(rest);
                if !paths.is_empty() && sender.send(paths).is_err() {
                    break;
                }
            }
        })
        .ok();

    InstanceAcquire::Primary(InstanceListener {
        receiver,
        socket_path: port_file,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_roundtrip_handles_spaces_and_empty_parts() {
        let paths = vec![
            PathBuf::from("/tmp/a picture.png"),
            PathBuf::from("/tmp/projekt.vpaint"),
        ];
        let encoded = encode_message(&paths);
        assert!(encoded.contains(&0));
        assert_eq!(decode_message(&encoded), paths);
        assert!(decode_message(&[]).is_empty());
        assert!(decode_message(&[0, 0]).is_empty());
        assert_eq!(
            decode_message(b"/tmp/a\0\0/tmp/b\0"),
            vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")]
        );
    }

    #[cfg(unix)]
    mod unix_tests {
        use super::*;
        use std::time::Duration;

        fn temp_socket(name: &str) -> PathBuf {
            let dir =
                std::env::temp_dir().join(format!("vpaint-instance-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("temp dir");
            dir.join("vpaint.sock")
        }

        #[test]
        fn socket_path_runtime_and_fallback() {
            assert_eq!(
                socket_path_in(Some(Path::new("/run/user/1000")), Some(1000)),
                PathBuf::from("/run/user/1000/vpaint.sock")
            );
            assert_eq!(
                socket_path_in(None, Some(1000)),
                PathBuf::from("/tmp/vpaint-1000.sock")
            );
            // Without a UID the path falls back to the process id (no panic).
            let path = socket_path_in(None, None);
            assert!(path.to_string_lossy().starts_with("/tmp/vpaint-"));
            assert!(path.to_string_lossy().ends_with(".sock"));
        }

        #[test]
        fn socket_roundtrip_delivers_paths() {
            let socket = temp_socket("roundtrip");
            let listener = bind_listener(&socket).expect("bind");
            let instance = spawn_listener(listener, socket.clone());
            let paths = vec![PathBuf::from("/tmp/one.png"), PathBuf::from("/tmp/two.png")];
            send_to_primary(&socket, &paths).expect("send");
            let received = instance
                .receiver
                .recv_timeout(Duration::from_secs(5))
                .expect("batch");
            assert_eq!(received, paths);
            assert_eq!(instance.socket_path(), socket.as_path());
            let _ = std::fs::remove_dir_all(socket.parent().unwrap_or(Path::new("/tmp")));
            let _ = std::fs::remove_file(&socket);
        }

        #[test]
        fn stale_socket_is_detected_removed_and_rebound() {
            let socket = temp_socket("stale");
            // Stale: the file exists, but nobody is listening.
            std::fs::write(&socket, b"stale").expect("write");
            assert!(send_to_primary(&socket, &[PathBuf::from("/tmp/x.png")]).is_err());
            let first = bind_listener(&socket);
            assert!(first.is_err(), "stale Socket blockiert bind");
            let _ = std::fs::remove_file(&socket);
            let listener = bind_listener(&socket).expect("rebind");
            drop(listener);
            let _ = std::fs::remove_dir_all(socket.parent().unwrap_or(Path::new("/tmp")));
        }

        #[test]
        fn bound_socket_has_owner_only_permissions() {
            let socket = temp_socket("perms");
            let listener = bind_listener(&socket).expect("bind");
            let mode = std::fs::metadata(&socket)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
            drop(listener);
            let _ = std::fs::remove_dir_all(socket.parent().unwrap_or(Path::new("/tmp")));
        }
    }
}
