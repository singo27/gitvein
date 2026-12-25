//! Cross-platform single-instance local IPC for GitVein.
//!
//! - **Unix (Linux/macOS)**: Unix domain socket (`$XDG_RUNTIME_DIR/gitvein/ipc.sock`
//!   or state-dir fallback) with `0o700` directory and `0o600` socket permissions,
//!   serialized stale-socket recovery on `ConnectionRefused`, and inode-checked RAII cleanup.
//! - **Windows**: Loopback `127.0.0.1:0` `TcpListener` paired with a per-user lockfile
//!   storing `{ port, token }` (128-bit hex token). Clients authenticate with the token
//!   before sending newline-delimited JSON commands.
//!
//! Zero external runtime crates (pure `std` networking + background OS thread +
//! `async_channel` delivery into GPUI).

use std::fmt;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(any(windows, test))]
use std::collections::hash_map::RandomState;
#[cfg(any(windows, test))]
use std::hash::{BuildHasher, Hasher};
#[cfg(any(windows, test))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(any(windows, test))]
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Default timeout for forwarding an open request to an existing primary instance.
pub const DEFAULT_IPC_TIMEOUT: Duration = Duration::from_millis(500);

/// Maximum byte length for a single newline-delimited IPC message.
const MAX_IPC_LINE_BYTES: u64 = 64 * 1024;

/// Capacity of the `async_channel` delivering incoming IPC requests to GPUI.
const IPC_CHANNEL_CAPACITY: usize = 64;

/// Request sent by a secondary CLI invocation to the primary running instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRequest {
    pub paths: Vec<PathBuf>,
    pub focus: bool,
}

/// Response sent by the primary instance back to the secondary CLI invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl OpenResponse {
    pub fn ok() -> Self {
        Self {
            ok: true,
            error: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(message.into()),
        }
    }
}

/// Platform-specific local IPC endpoint location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcEndpoint {
    pub path: PathBuf,
}

impl IpcEndpoint {
    /// Resolves the default per-user IPC endpoint path.
    ///
    /// - On Unix: `$XDG_RUNTIME_DIR/gitvein/ipc.sock`, falling back to
    ///   `<state_dir>/ipc.sock`.
    /// - On Windows: `<state_dir>/ipc.lock`.
    pub fn default_for_state_path(state_path: &Path) -> Self {
        let state_dir = state_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir);

        #[cfg(unix)]
        {
            let xdg_runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
            Self {
                path: resolve_unix_socket_path(xdg_runtime.as_deref(), &state_dir),
            }
        }

        #[cfg(windows)]
        {
            Self {
                path: state_dir.join("ipc.lock"),
            }
        }
    }

    /// Creates an endpoint at an explicit path (useful for tests or overrides).
    #[cfg(test)]
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }
}

/// Resolves the Unix domain socket path given an optional `XDG_RUNTIME_DIR` and state directory.
#[cfg(unix)]
pub fn resolve_unix_socket_path(xdg_runtime_dir: Option<&Path>, state_dir: &Path) -> PathBuf {
    if let Some(runtime_dir) = xdg_runtime_dir {
        if !runtime_dir.as_os_str().is_empty() {
            return runtime_dir.join("gitvein").join("ipc.sock");
        }
    }
    state_dir.join("ipc.sock")
}

/// Result of attempting single-instance negotiation on startup.
pub enum SingleInstanceOutcome {
    /// Another GitVein instance accepted our request; caller should exit with status 0.
    Forwarded,
    /// No primary instance was running (or a stale endpoint was recovered); this process
    /// is now the primary instance. Keep `guard` alive until normal shutdown.
    Primary {
        guard: IpcServerGuard,
        rx: async_channel::Receiver<OpenRequest>,
    },
}

/// Errors that can occur during IPC setup or forwarding.
#[derive(Debug)]
pub enum IpcError {
    Io(io::Error),
    Protocol(String),
    Rejected(String),
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "IPC I/O error: {err}"),
            Self::Protocol(msg) => write!(f, "IPC protocol error: {msg}"),
            Self::Rejected(msg) => write!(f, "primary instance rejected request: {msg}"),
        }
    }
}

impl std::error::Error for IpcError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Protocol(_) | Self::Rejected(_) => None,
        }
    }
}

impl From<io::Error> for IpcError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// RAII guard for the running local IPC server.
///
/// Dropping this guard signals the background accept thread to exit, wakes it up,
/// joins it when safe, and removes the socket or lockfile (only if it still belongs
/// to this server instance).
pub struct IpcServerGuard {
    inner: Option<GuardInner>,
}

enum GuardInner {
    #[cfg(unix)]
    Unix(unix_ipc::UnixServerGuard),
    #[cfg(any(windows, test))]
    Tcp(tcp_ipc::TcpServerGuard),
}

impl fmt::Debug for IpcServerGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IpcServerGuard")
            .field("active", &self.inner.is_some())
            .finish()
    }
}

impl Drop for IpcServerGuard {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            match inner {
                #[cfg(unix)]
                GuardInner::Unix(guard) => drop(guard),
                #[cfg(any(windows, test))]
                GuardInner::Tcp(guard) => drop(guard),
            }
        }
    }
}

/// Attempts to forward `request` to an already-running primary instance within `timeout`.
/// If no primary instance is listening, recovers any stale socket/lockfile and binds
/// this process as the primary IPC server on a background OS thread.
pub fn try_forward_or_start_server(
    endpoint: &IpcEndpoint,
    request: &OpenRequest,
    timeout: Duration,
) -> Result<SingleInstanceOutcome, IpcError> {
    #[cfg(unix)]
    {
        unix_ipc::try_forward_or_start_server(&endpoint.path, request, timeout)
    }

    #[cfg(windows)]
    {
        tcp_ipc::try_forward_or_start_server(&endpoint.path, request, timeout)
    }
}

/// Attempts to send an `OpenRequest` to an existing primary instance without starting a server.
#[cfg(test)]
pub fn send_open_request(
    endpoint: &IpcEndpoint,
    request: &OpenRequest,
    timeout: Duration,
) -> Result<OpenResponse, IpcError> {
    #[cfg(unix)]
    {
        unix_ipc::send_open_request(&endpoint.path, request, timeout)
    }

    #[cfg(windows)]
    {
        tcp_ipc::send_open_request(&endpoint.path, request, timeout)
    }
}

/// Starts the IPC server directly at `endpoint`, recovering any stale socket/lockfile.
#[cfg(test)]
pub fn start_server(
    endpoint: &IpcEndpoint,
    timeout: Duration,
) -> Result<(IpcServerGuard, async_channel::Receiver<OpenRequest>), IpcError> {
    #[cfg(unix)]
    {
        unix_ipc::start_server(&endpoint.path, timeout)
    }

    #[cfg(windows)]
    {
        tcp_ipc::start_server(&endpoint.path, timeout)
    }
}

fn read_bounded_line<R: BufRead>(reader: &mut R) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    let mut limited = reader.take(MAX_IPC_LINE_BYTES + 1);
    let n = limited.read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() as u64 > MAX_IPC_LINE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPC message exceeds maximum line length",
        ));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn write_json_line<W: Write, T: Serialize>(writer: &mut W, value: &T) -> io::Result<()> {
    let encoded = serde_json::to_string(value)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    writer.write_all(encoded.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn deliver_request(tx: &async_channel::Sender<OpenRequest>, raw_line: &str) -> OpenResponse {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return OpenResponse::err("empty IPC request");
    }
    match serde_json::from_str::<OpenRequest>(trimmed) {
        Ok(request) => match tx.try_send(request) {
            Ok(()) => OpenResponse::ok(),
            Err(async_channel::TrySendError::Full(_)) => {
                OpenResponse::err("primary instance queue is full")
            }
            Err(async_channel::TrySendError::Closed(_)) => {
                OpenResponse::err("primary instance is shutting down")
            }
        },
        Err(err) => OpenResponse::err(format!("invalid JSON request: {err}")),
    }
}

#[cfg(any(windows, test))]
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&lhs, &rhs) in a.iter().zip(b.iter()) {
        diff |= lhs ^ rhs;
    }
    diff == 0
}

#[cfg(any(windows, test))]
fn generate_token_hex_128() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();

    // `RandomState::new()` seeds each SipHash instance from the OS CSPRNG.
    let mut h1 = RandomState::new().build_hasher();
    h1.write_u64(seq);
    h1.write_u32(pid);
    h1.write_u128(nanos);
    let hi = h1.finish();

    let mut h2 = RandomState::new().build_hasher();
    h2.write_u64(hi ^ seq.rotate_left(17));
    h2.write_u32(pid.rotate_right(5));
    h2.write_u128(nanos.wrapping_add(1));
    let lo = h2.finish();

    format!("{hi:016x}{lo:016x}")
}

#[cfg(unix)]
mod unix_ipc {
    use std::fs::{self, OpenOptions, Permissions};
    use std::io::{self, BufReader, ErrorKind};
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, SystemTime};

    use tracing::{debug, warn};

    use super::{
        deliver_request, read_bounded_line, write_json_line, GuardInner, IpcError, IpcServerGuard,
        OpenRequest, OpenResponse, SingleInstanceOutcome, IPC_CHANNEL_CAPACITY,
    };

    const BIND_LOCK_STALE_AGE: Duration = Duration::from_secs(5);
    const BIND_LOCK_MAX_RETRIES: usize = 20;
    const BIND_LOCK_RETRY_DELAY: Duration = Duration::from_millis(25);

    pub(super) struct UnixServerGuard {
        socket_path: PathBuf,
        dev: u64,
        ino: u64,
        shutdown: Arc<AtomicBool>,
        exited: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for UnixServerGuard {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::SeqCst);

            // Wake the blocking `accept()` loop if our socket is still present.
            let should_join = if socket_matches_owner(&self.socket_path, self.dev, self.ino) {
                match UnixStream::connect(&self.socket_path) {
                    Ok(_) => true,
                    Err(err) => {
                        err.kind() == ErrorKind::ConnectionRefused
                            || self.exited.load(Ordering::SeqCst)
                    }
                }
            } else {
                self.exited.load(Ordering::SeqCst)
            };

            if should_join {
                if let Some(handle) = self.thread.take() {
                    let _ = handle.join();
                }
            }

            if socket_matches_owner(&self.socket_path, self.dev, self.ino) {
                if let Err(err) = fs::remove_file(&self.socket_path) {
                    if err.kind() != ErrorKind::NotFound {
                        warn!(
                            path = %self.socket_path.display(),
                            "failed to remove Unix IPC socket on shutdown: {err}"
                        );
                    }
                }
            }
        }
    }

    struct BindLockGuard {
        path: PathBuf,
    }

    impl BindLockGuard {
        fn acquire(socket_path: &Path) -> io::Result<Self> {
            let lock_path = bind_lock_path(socket_path);
            for _ in 0..BIND_LOCK_MAX_RETRIES {
                match OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&lock_path)
                {
                    Ok(_) => return Ok(Self { path: lock_path }),
                    Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                        if is_stale_lockfile(&lock_path) {
                            let _ = fs::remove_file(&lock_path);
                            continue;
                        }
                        thread::sleep(BIND_LOCK_RETRY_DELAY);
                    }
                    Err(err) => return Err(err),
                }
            }
            // Fallback: clear lock if still stuck after retries and try once more.
            let _ = fs::remove_file(&lock_path);
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)?;
            Ok(Self { path: lock_path })
        }
    }

    impl Drop for BindLockGuard {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    fn bind_lock_path(socket_path: &Path) -> PathBuf {
        let mut os = socket_path.as_os_str().to_os_string();
        os.push(".bind.lock");
        PathBuf::from(os)
    }

    fn is_stale_lockfile(path: &Path) -> bool {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return false;
        };
        let Ok(modified) = meta.modified() else {
            return false;
        };
        SystemTime::now()
            .duration_since(modified)
            .map(|age| age >= BIND_LOCK_STALE_AGE)
            .unwrap_or(false)
    }

    fn socket_matches_owner(path: &Path, expected_dev: u64, expected_ino: u64) -> bool {
        fs::symlink_metadata(path)
            .map(|meta| {
                meta.file_type().is_socket()
                    && meta.dev() == expected_dev
                    && meta.ino() == expected_ino
            })
            .unwrap_or(false)
    }

    fn ensure_socket_parent_dir(socket_path: &Path) -> io::Result<()> {
        if let Some(parent) = socket_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
                fs::set_permissions(parent, Permissions::from_mode(0o700))?;
            }
        }
        Ok(())
    }

    fn exchange_on_stream(
        mut stream: UnixStream,
        request: &OpenRequest,
        timeout: Duration,
    ) -> Result<OpenResponse, IpcError> {
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;

        write_json_line(&mut stream, request)?;

        let mut reader = BufReader::new(stream);
        let Some(line) = read_bounded_line(&mut reader)? else {
            return Err(IpcError::Protocol(
                "primary instance closed IPC connection without a response".to_string(),
            ));
        };
        serde_json::from_str::<OpenResponse>(line.trim())
            .map_err(|err| IpcError::Protocol(format!("invalid JSON response: {err}")))
    }

    #[cfg(test)]
    pub(super) fn send_open_request(
        socket_path: &Path,
        request: &OpenRequest,
        timeout: Duration,
    ) -> Result<OpenResponse, IpcError> {
        let stream = UnixStream::connect(socket_path)?;
        exchange_on_stream(stream, request, timeout)
    }

    enum BindOrConnected {
        Bound {
            listener: UnixListener,
            dev: u64,
            ino: u64,
        },
        Connected(UnixStream),
    }

    fn bind_or_connect(socket_path: &Path) -> Result<BindOrConnected, IpcError> {
        ensure_socket_parent_dir(socket_path)?;

        // Fast path: bind directly if no socket exists yet.
        match UnixListener::bind(socket_path) {
            Ok(listener) => {
                fs::set_permissions(socket_path, Permissions::from_mode(0o600))?;
                let meta = fs::symlink_metadata(socket_path)?;
                return Ok(BindOrConnected::Bound {
                    listener,
                    dev: meta.dev(),
                    ino: meta.ino(),
                });
            }
            Err(err) if err.kind() == ErrorKind::AddrInUse => {}
            Err(err) => return Err(IpcError::Io(err)),
        }

        // Serialized stale-socket check & recovery so concurrent starters cannot unlink
        // each other's freshly bound sockets.
        let _bind_lock = BindLockGuard::acquire(socket_path)?;

        match UnixStream::connect(socket_path) {
            Ok(stream) => return Ok(BindOrConnected::Connected(stream)),
            Err(err) if err.kind() == ErrorKind::ConnectionRefused => {
                let meta = fs::symlink_metadata(socket_path)?;
                if !meta.file_type().is_socket() {
                    return Err(IpcError::Protocol(format!(
                        "refusing to remove non-socket path at {}",
                        socket_path.display()
                    )));
                }
                debug!(
                    path = %socket_path.display(),
                    "removing stale Unix IPC socket after ConnectionRefused"
                );
                if let Err(rm_err) = fs::remove_file(socket_path) {
                    if rm_err.kind() != ErrorKind::NotFound {
                        return Err(IpcError::Io(rm_err));
                    }
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(IpcError::Io(err)),
        }

        let listener = UnixListener::bind(socket_path)?;
        fs::set_permissions(socket_path, Permissions::from_mode(0o600))?;
        let meta = fs::symlink_metadata(socket_path)?;
        Ok(BindOrConnected::Bound {
            listener,
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }

    fn spawn_unix_server(
        socket_path: PathBuf,
        listener: UnixListener,
        dev: u64,
        ino: u64,
        io_timeout: Duration,
    ) -> Result<(IpcServerGuard, async_channel::Receiver<OpenRequest>), IpcError> {
        let (tx, rx) = async_channel::bounded::<OpenRequest>(IPC_CHANNEL_CAPACITY);
        let shutdown = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));

        let shutdown_bg = Arc::clone(&shutdown);
        let exited_bg = Arc::clone(&exited);

        let handle = thread::Builder::new()
            .name("gitvein-ipc-unix".to_string())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if shutdown_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    match incoming {
                        Ok(stream) => {
                            if shutdown_bg.load(Ordering::SeqCst) {
                                break;
                            }
                            handle_unix_client(stream, &tx, io_timeout);
                        }
                        Err(err) => {
                            if shutdown_bg.load(Ordering::SeqCst) {
                                break;
                            }
                            warn!("Unix IPC accept error: {err}");
                        }
                    }
                }
                exited_bg.store(true, Ordering::SeqCst);
            })?;

        let guard = IpcServerGuard {
            inner: Some(GuardInner::Unix(UnixServerGuard {
                socket_path,
                dev,
                ino,
                shutdown,
                exited,
                thread: Some(handle),
            })),
        };

        Ok((guard, rx))
    }

    fn handle_unix_client(
        mut stream: UnixStream,
        tx: &async_channel::Sender<OpenRequest>,
        io_timeout: Duration,
    ) {
        let _ = stream.set_read_timeout(Some(io_timeout));
        let _ = stream.set_write_timeout(Some(io_timeout));

        let Ok(cloned) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(cloned);
        match read_bounded_line(&mut reader) {
            Ok(Some(line)) => {
                let response = deliver_request(tx, &line);
                if let Err(err) = write_json_line(&mut stream, &response) {
                    debug!("failed to send Unix IPC response: {err}");
                }
            }
            Ok(None) => {
                // Empty connection (e.g. shutdown wakeup or probe) — close silently.
            }
            Err(err) => {
                let response = OpenResponse::err(format!("failed to read IPC request: {err}"));
                let _ = write_json_line(&mut stream, &response);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn start_server(
        socket_path: &Path,
        io_timeout: Duration,
    ) -> Result<(IpcServerGuard, async_channel::Receiver<OpenRequest>), IpcError> {
        match bind_or_connect(socket_path)? {
            BindOrConnected::Bound { listener, dev, ino } => {
                spawn_unix_server(socket_path.to_path_buf(), listener, dev, ino, io_timeout)
            }
            BindOrConnected::Connected(_) => Err(IpcError::Io(io::Error::new(
                ErrorKind::AddrInUse,
                "another GitVein primary instance is already listening",
            ))),
        }
    }

    pub(super) fn try_forward_or_start_server(
        socket_path: &Path,
        request: &OpenRequest,
        timeout: Duration,
    ) -> Result<SingleInstanceOutcome, IpcError> {
        // First try connecting directly to an active primary instance.
        match UnixStream::connect(socket_path) {
            Ok(stream) => {
                let response = exchange_on_stream(stream, request, timeout)?;
                return if response.ok {
                    Ok(SingleInstanceOutcome::Forwarded)
                } else {
                    Err(IpcError::Rejected(
                        response
                            .error
                            .unwrap_or_else(|| "unknown error".to_string()),
                    ))
                };
            }
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::NotFound | ErrorKind::ConnectionRefused
                ) => {}
            Err(err) => return Err(IpcError::Io(err)),
        }

        // No active primary responded; attempt serialized stale-socket recovery & bind.
        match bind_or_connect(socket_path)? {
            BindOrConnected::Bound { listener, dev, ino } => {
                let (guard, rx) =
                    spawn_unix_server(socket_path.to_path_buf(), listener, dev, ino, timeout)?;
                Ok(SingleInstanceOutcome::Primary { guard, rx })
            }
            BindOrConnected::Connected(stream) => {
                // Another instance won the bind race; forward to it instead.
                let response = exchange_on_stream(stream, request, timeout)?;
                if response.ok {
                    Ok(SingleInstanceOutcome::Forwarded)
                } else {
                    Err(IpcError::Rejected(
                        response
                            .error
                            .unwrap_or_else(|| "unknown error".to_string()),
                    ))
                }
            }
        }
    }
}

#[cfg(any(windows, test))]
mod tcp_ipc {
    use std::fs;
    use std::io::{self, BufReader, ErrorKind, Write};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use serde::{Deserialize, Serialize};
    use tracing::{debug, warn};

    use super::{
        constant_time_eq, deliver_request, generate_token_hex_128, read_bounded_line,
        write_json_line, GuardInner, IpcError, IpcServerGuard, OpenRequest, OpenResponse,
        SingleInstanceOutcome, IPC_CHANNEL_CAPACITY,
    };

    const AUTH_PREFIX: &str = "AUTH ";
    const PING_PREFIX: &str = "PING ";

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub(super) struct LockFileData {
        pub port: u16,
        pub token: String,
    }

    pub(super) struct TcpServerGuard {
        lockfile_path: PathBuf,
        port: u16,
        token: String,
        shutdown: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for TcpServerGuard {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::SeqCst);

            // Wake blocking `accept()` on loopback.
            let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port);
            let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(100));

            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }

            // Only delete the lockfile if it still points to our instance token.
            if let Ok(existing) = read_lockfile(&self.lockfile_path) {
                if existing.port == self.port
                    && constant_time_eq(existing.token.as_bytes(), self.token.as_bytes())
                {
                    if let Err(err) = fs::remove_file(&self.lockfile_path) {
                        if err.kind() != ErrorKind::NotFound {
                            warn!(
                                path = %self.lockfile_path.display(),
                                "failed to remove TCP IPC lockfile on shutdown: {err}"
                            );
                        }
                    }
                }
            }
        }
    }

    pub(super) fn read_lockfile(lockfile_path: &Path) -> io::Result<LockFileData> {
        let raw = fs::read_to_string(lockfile_path)?;
        let data: LockFileData = serde_json::from_str(raw.trim())
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        if data.port == 0 || data.token.len() != 32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "malformed IPC lockfile",
            ));
        }
        Ok(data)
    }

    fn write_lockfile_atomic(lockfile_path: &Path, data: &LockFileData) -> io::Result<()> {
        static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

        if let Some(parent) = lockfile_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(
            ".{}.tmp.{}.{seq}",
            lockfile_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("ipc.lock"),
            std::process::id()
        );
        let tmp_path = lockfile_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(tmp_name);

        let payload = serde_json::to_string(data)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        fs::write(&tmp_path, format!("{payload}\n"))?;

        match fs::rename(&tmp_path, lockfile_path) {
            Ok(()) => Ok(()),
            Err(_) => {
                // On Windows, `rename` fails if destination already exists; remove stale file first.
                let _ = fs::remove_file(lockfile_path);
                let res = fs::rename(&tmp_path, lockfile_path);
                if res.is_err() {
                    let _ = fs::remove_file(&tmp_path);
                }
                res
            }
        }
    }

    fn send_with_lock(
        lock: &LockFileData,
        request: &OpenRequest,
        timeout: Duration,
    ) -> Result<OpenResponse, IpcError> {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), lock.port);
        let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;

        // Authenticate with the 128-bit hex token before sending the JSON command.
        writeln!(stream, "{AUTH_PREFIX}{}", lock.token)?;
        write_json_line(&mut stream, request)?;

        let mut reader = BufReader::new(stream);
        let Some(line) = read_bounded_line(&mut reader)? else {
            return Err(IpcError::Protocol(
                "primary instance closed TCP IPC connection without a response".to_string(),
            ));
        };
        serde_json::from_str::<OpenResponse>(line.trim())
            .map_err(|err| IpcError::Protocol(format!("invalid JSON response: {err}")))
    }

    fn ping_primary(lock: &LockFileData, timeout: Duration) -> bool {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), lock.port);
        let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));
        if writeln!(stream, "{PING_PREFIX}{}", lock.token).is_err() || stream.flush().is_err() {
            return false;
        }
        let mut reader = BufReader::new(stream);
        let Ok(Some(line)) = read_bounded_line(&mut reader) else {
            return false;
        };
        serde_json::from_str::<OpenResponse>(line.trim())
            .map(|resp| resp.ok)
            .unwrap_or(false)
    }

    #[cfg(test)]
    pub(super) fn send_open_request(
        lockfile_path: &Path,
        request: &OpenRequest,
        timeout: Duration,
    ) -> Result<OpenResponse, IpcError> {
        let lock = read_lockfile(lockfile_path)?;
        send_with_lock(&lock, request, timeout)
    }

    pub(super) fn start_server(
        lockfile_path: &Path,
        io_timeout: Duration,
    ) -> Result<(IpcServerGuard, async_channel::Receiver<OpenRequest>), IpcError> {
        if let Ok(existing) = read_lockfile(lockfile_path) {
            if ping_primary(&existing, io_timeout.min(Duration::from_millis(250))) {
                return Err(IpcError::Io(io::Error::new(
                    ErrorKind::AddrInUse,
                    "another GitVein primary instance is already listening",
                )));
            }
            debug!(
                path = %lockfile_path.display(),
                "recovering stale TCP IPC lockfile"
            );
        }

        let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))?;
        let port = listener.local_addr()?.port();
        let token = generate_token_hex_128();
        let lock = LockFileData {
            port,
            token: token.clone(),
        };
        write_lockfile_atomic(lockfile_path, &lock)?;

        let (tx, rx) = async_channel::bounded::<OpenRequest>(IPC_CHANNEL_CAPACITY);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let expected_token = token.clone();

        let handle = thread::Builder::new()
            .name("gitvein-ipc-tcp".to_string())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if shutdown_bg.load(Ordering::SeqCst) {
                        break;
                    }
                    match incoming {
                        Ok(stream) => {
                            if shutdown_bg.load(Ordering::SeqCst) {
                                break;
                            }
                            handle_tcp_client(stream, &expected_token, &tx, io_timeout);
                        }
                        Err(err) => {
                            if shutdown_bg.load(Ordering::SeqCst) {
                                break;
                            }
                            warn!("TCP IPC accept error: {err}");
                        }
                    }
                }
            })?;

        let guard = IpcServerGuard {
            inner: Some(GuardInner::Tcp(TcpServerGuard {
                lockfile_path: lockfile_path.to_path_buf(),
                port,
                token,
                shutdown,
                thread: Some(handle),
            })),
        };

        Ok((guard, rx))
    }

    fn handle_tcp_client(
        mut stream: TcpStream,
        expected_token: &str,
        tx: &async_channel::Sender<OpenRequest>,
        io_timeout: Duration,
    ) {
        let _ = stream.set_read_timeout(Some(io_timeout));
        let _ = stream.set_write_timeout(Some(io_timeout));

        let Ok(cloned) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(cloned);

        let first_line = match read_bounded_line(&mut reader) {
            Ok(Some(line)) => line,
            Ok(None) => return,
            Err(err) => {
                let _ = write_json_line(
                    &mut stream,
                    &OpenResponse::err(format!("failed to read auth line: {err}")),
                );
                return;
            }
        };

        let trimmed = first_line.trim_end_matches(['\r', '\n']);

        if let Some(provided) = trimmed.strip_prefix(PING_PREFIX) {
            let response = if constant_time_eq(provided.as_bytes(), expected_token.as_bytes()) {
                OpenResponse::ok()
            } else {
                OpenResponse::err("unauthorized")
            };
            let _ = write_json_line(&mut stream, &response);
            return;
        }

        let Some(provided) = trimmed.strip_prefix(AUTH_PREFIX) else {
            let _ = write_json_line(&mut stream, &OpenResponse::err("unauthorized"));
            return;
        };

        if !constant_time_eq(provided.as_bytes(), expected_token.as_bytes()) {
            let _ = write_json_line(&mut stream, &OpenResponse::err("unauthorized"));
            return;
        }

        match read_bounded_line(&mut reader) {
            Ok(Some(cmd_line)) => {
                let response = deliver_request(tx, &cmd_line);
                if let Err(err) = write_json_line(&mut stream, &response) {
                    debug!("failed to send TCP IPC response: {err}");
                }
            }
            Ok(None) => {
                let _ = write_json_line(&mut stream, &OpenResponse::err("missing IPC command"));
            }
            Err(err) => {
                let _ = write_json_line(
                    &mut stream,
                    &OpenResponse::err(format!("failed to read IPC request: {err}")),
                );
            }
        }
    }

    pub(super) fn try_forward_or_start_server(
        lockfile_path: &Path,
        request: &OpenRequest,
        timeout: Duration,
    ) -> Result<SingleInstanceOutcome, IpcError> {
        if let Ok(existing) = read_lockfile(lockfile_path) {
            match send_with_lock(&existing, request, timeout) {
                Ok(response) if response.ok => return Ok(SingleInstanceOutcome::Forwarded),
                Ok(response) => {
                    // Primary responded cleanly with an explicit rejection.
                    if response.error.as_deref() != Some("unauthorized") {
                        return Err(IpcError::Rejected(
                            response
                                .error
                                .unwrap_or_else(|| "unknown error".to_string()),
                        ));
                    }
                    // Unauthorized means port was likely recycled or token stale; fall through to rebind.
                }
                Err(_) => {
                    // Connection refused / timed out / invalid protocol: stale lockfile.
                }
            }
        }

        let (guard, rx) = start_server(lockfile_path, timeout)?;
        Ok(SingleInstanceOutcome::Primary { guard, rx })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_cli_args, CliAction, CliParseError};
    use std::fs;
    use std::io::BufReader;

    struct TestTempDir {
        path: PathBuf,
    }

    impl TestTempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(1);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("gitvein-ipc-{label}-{}-{n}", std::process::id()));
            fs::create_dir_all(&path).expect("create temp test dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn cli_parses_new_window_and_positional_paths() {
        let action = parse_cli_args(["--new-window", "/tmp/repo-a", "/tmp/file.rs"])
            .expect("parse --new-window");
        match action {
            CliAction::Run(args) => {
                assert!(args.new_window);
                assert_eq!(
                    args.paths,
                    vec![PathBuf::from("/tmp/repo-a"), PathBuf::from("/tmp/file.rs")]
                );
            }
            other => panic!("expected Run, got {other:?}"),
        }

        let short = parse_cli_args(["-n", "workspace.code-workspace"]).expect("parse -n");
        match short {
            CliAction::Run(args) => {
                assert!(args.new_window);
                assert_eq!(args.paths, vec![PathBuf::from("workspace.code-workspace")]);
            }
            other => panic!("expected Run, got {other:?}"),
        }

        let default_mode = parse_cli_args(["."]).expect("parse positional");
        match default_mode {
            CliAction::Run(args) => {
                assert!(!args.new_window);
                assert_eq!(args.paths, vec![PathBuf::from(".")]);
            }
            other => panic!("expected Run, got {other:?}"),
        }
    }

    #[test]
    fn cli_handles_help_version_psn_double_dash_and_unknown_flags() {
        assert_eq!(parse_cli_args(["--help"]), Ok(CliAction::PrintHelp));
        assert_eq!(parse_cli_args(["-h"]), Ok(CliAction::PrintHelp));
        assert_eq!(parse_cli_args(["--version"]), Ok(CliAction::PrintVersion));
        assert_eq!(parse_cli_args(["-V"]), Ok(CliAction::PrintVersion));

        // macOS Finder passes -psn_* arguments that must be ignored.
        let psn = parse_cli_args(["-psn_0_12345", "/tmp/repo"]).expect("ignore -psn_");
        match psn {
            CliAction::Run(args) => {
                assert!(!args.new_window);
                assert_eq!(args.paths, vec![PathBuf::from("/tmp/repo")]);
            }
            other => panic!("expected Run, got {other:?}"),
        }

        // `--` allows positional paths beginning with `-`.
        let dash_path = parse_cli_args(["--", "-weird-dir"]).expect("double dash");
        match dash_path {
            CliAction::Run(args) => {
                assert_eq!(args.paths, vec![PathBuf::from("-weird-dir")]);
            }
            other => panic!("expected Run, got {other:?}"),
        }

        // Unknown flags fail cleanly.
        assert_eq!(
            parse_cli_args(["--does-not-exist"]),
            Err(CliParseError::UnknownFlag("--does-not-exist".to_string()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_path_resolution_prefers_xdg_runtime_dir() {
        let runtime = Path::new("/run/user/1000");
        let state = Path::new("/home/alice/.local/state/gitvein");
        assert_eq!(
            resolve_unix_socket_path(Some(runtime), state),
            PathBuf::from("/run/user/1000/gitvein/ipc.sock")
        );
        assert_eq!(
            resolve_unix_socket_path(Some(Path::new("")), state),
            PathBuf::from("/home/alice/.local/state/gitvein/ipc.sock")
        );
        assert_eq!(
            resolve_unix_socket_path(None, state),
            PathBuf::from("/home/alice/.local/state/gitvein/ipc.sock")
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_primary_bind_forward_ack_permissions_and_raii_cleanup() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TestTempDir::new("primary");
        let sock_dir = dir.path().join("run");
        let sock_path = sock_dir.join("ipc.sock");
        let endpoint = IpcEndpoint::at(sock_path.clone());

        let initial_req = OpenRequest {
            paths: vec![PathBuf::from("/tmp/first")],
            focus: true,
        };

        let (guard, rx) =
            match try_forward_or_start_server(&endpoint, &initial_req, DEFAULT_IPC_TIMEOUT)
                .expect("primary bind should succeed")
            {
                SingleInstanceOutcome::Primary { guard, rx } => (guard, rx),
                SingleInstanceOutcome::Forwarded => panic!("expected Primary, got Forwarded"),
            };

        // Verify strict permissions: 0o700 dir, 0o600 socket.
        let dir_mode = fs::metadata(&sock_dir)
            .expect("dir metadata")
            .permissions()
            .mode()
            & 0o777;
        let sock_mode = fs::symlink_metadata(&sock_path)
            .expect("socket metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "socket directory should be 0o700");
        assert_eq!(sock_mode, 0o600, "socket file should be 0o600");

        // Second instance forwards its request and receives ok ack.
        let forwarded_req = OpenRequest {
            paths: vec![
                PathBuf::from("/tmp/repo-b"),
                PathBuf::from("/tmp/repo-b/README.md"),
            ],
            focus: true,
        };
        let outcome = try_forward_or_start_server(&endpoint, &forwarded_req, DEFAULT_IPC_TIMEOUT)
            .expect("client forward should succeed");
        assert!(matches!(outcome, SingleInstanceOutcome::Forwarded));

        // Primary receives the exact OpenRequest on the async channel.
        let received = rx.recv_blocking().expect("receive forwarded request");
        assert_eq!(received, forwarded_req);

        // Direct send_open_request also succeeds with ok=true.
        let direct_req = OpenRequest {
            paths: vec![],
            focus: true,
        };
        let resp = send_open_request(&endpoint, &direct_req, DEFAULT_IPC_TIMEOUT)
            .expect("direct send should succeed");
        assert_eq!(resp, OpenResponse::ok());
        assert_eq!(
            rx.recv_blocking().expect("receive direct request"),
            direct_req
        );

        // RAII cleanup removes the socket file on drop.
        drop(guard);
        assert!(
            !sock_path.exists(),
            "socket path should be removed when IpcServerGuard drops"
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_stale_socket_recovery_on_connection_refused() {
        use std::os::unix::net::UnixListener;

        let dir = TestTempDir::new("stale");
        let sock_path = dir.path().join("ipc.sock");
        let endpoint = IpcEndpoint::at(sock_path.clone());

        // Create a real Unix socket and drop the listener without deleting the file,
        // simulating a crashed primary process leaving a stale socket behind.
        {
            let _stale_listener = UnixListener::bind(&sock_path).expect("bind stale socket");
        }
        assert!(sock_path.exists(), "stale socket file should exist on disk");

        let req = OpenRequest {
            paths: vec![PathBuf::from("/tmp/recovered")],
            focus: true,
        };

        // Recovery should detect ConnectionRefused, unlink the stale socket, and bind cleanly.
        let (guard, rx) = match try_forward_or_start_server(&endpoint, &req, DEFAULT_IPC_TIMEOUT)
            .expect("stale socket recovery should bind new primary")
        {
            SingleInstanceOutcome::Primary { guard, rx } => (guard, rx),
            SingleInstanceOutcome::Forwarded => {
                panic!("expected Primary after stale recovery, got Forwarded")
            }
        };

        // Verify a client can now forward to the newly recovered primary.
        let second_req = OpenRequest {
            paths: vec![PathBuf::from("/tmp/after-recovery")],
            focus: false,
        };
        let resp = send_open_request(&endpoint, &second_req, DEFAULT_IPC_TIMEOUT)
            .expect("forward after recovery should succeed");
        assert_eq!(resp, OpenResponse::ok());
        assert_eq!(rx.recv_blocking().expect("recv after recovery"), second_req);

        drop(guard);
        assert!(!sock_path.exists());
    }

    #[test]
    fn tcp_loopback_token_auth_forward_stale_recovery_and_raii_cleanup() {
        use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};

        let dir = TestTempDir::new("tcp");
        let lock_path = dir.path().join("ipc.lock");

        // Grab an unused ephemeral port and immediately close it to simulate a crashed primary.
        let closed_port = {
            let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
                .expect("bind ephemeral port");
            listener.local_addr().expect("local addr").port()
        };
        let stale_lock = tcp_ipc::LockFileData {
            port: closed_port,
            token: "0123456789abcdef0123456789abcdef".to_string(),
        };
        fs::write(
            &lock_path,
            serde_json::to_string(&stale_lock).expect("serialize stale lock"),
        )
        .expect("write stale lock");

        let initial_req = OpenRequest {
            paths: vec![PathBuf::from("/tmp/win-initial")],
            focus: true,
        };

        let (guard, rx) = match tcp_ipc::try_forward_or_start_server(
            &lock_path,
            &initial_req,
            DEFAULT_IPC_TIMEOUT,
        )
        .expect("TCP server should recover stale lockfile and bind")
        {
            SingleInstanceOutcome::Primary { guard, rx } => (guard, rx),
            SingleInstanceOutcome::Forwarded => panic!("expected Primary, got Forwarded"),
        };

        let lock = tcp_ipc::read_lockfile(&lock_path).expect("read active lockfile");
        assert_ne!(lock.port, 0);
        assert_eq!(lock.token.len(), 32);
        assert!(lock.token.chars().all(|c| c.is_ascii_hexdigit()));

        // An unauthenticated client with the wrong token must be rejected without enqueuing.
        {
            let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), lock.port);
            let mut bad_stream =
                TcpStream::connect_timeout(&addr, DEFAULT_IPC_TIMEOUT).expect("connect bad");
            bad_stream
                .set_read_timeout(Some(DEFAULT_IPC_TIMEOUT))
                .expect("set timeout");
            writeln!(bad_stream, "AUTH 00000000000000000000000000000000").expect("write bad auth");
            write_json_line(&mut bad_stream, &initial_req).expect("write cmd");
            let mut reader = BufReader::new(bad_stream);
            let line = read_bounded_line(&mut reader)
                .expect("read bad response")
                .expect("non-empty response");
            let resp: OpenResponse = serde_json::from_str(line.trim()).expect("parse response");
            assert!(!resp.ok);
            assert_eq!(resp.error.as_deref(), Some("unauthorized"));
        }
        assert!(
            rx.try_recv().is_err(),
            "unauthorized request must not be delivered"
        );

        // Authenticated second client forwards cleanly.
        let forwarded_req = OpenRequest {
            paths: vec![PathBuf::from("C:\\Projects\\gitvein")],
            focus: true,
        };
        let outcome =
            tcp_ipc::try_forward_or_start_server(&lock_path, &forwarded_req, DEFAULT_IPC_TIMEOUT)
                .expect("authenticated forward should succeed");
        assert!(matches!(outcome, SingleInstanceOutcome::Forwarded));
        assert_eq!(
            rx.recv_blocking().expect("receive tcp request"),
            forwarded_req
        );

        // RAII guard removes lockfile on drop.
        drop(guard);
        assert!(
            !lock_path.exists(),
            "TCP IPC lockfile should be removed when IpcServerGuard drops"
        );
    }

    #[test]
    fn token_generator_produces_unique_128_bit_hex_tokens() {
        let t1 = generate_token_hex_128();
        let t2 = generate_token_hex_128();
        assert_eq!(t1.len(), 32);
        assert_eq!(t2.len(), 32);
        assert!(t1.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(t2.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(t1, t2);
    }

    #[cfg(unix)]
    #[test]
    fn unix_start_server_errors_when_primary_alive_and_refuses_non_socket() {
        let dir = TestTempDir::new("safety");

        // Regular file at socket path must never be unlinked.
        let regular_path = dir.path().join("not-a-socket");
        fs::write(&regular_path, b"keep me").expect("write regular file");
        let regular_ep = IpcEndpoint::at(regular_path.clone());
        let err = start_server(&regular_ep, DEFAULT_IPC_TIMEOUT)
            .expect_err("must refuse regular file at socket path");
        assert!(matches!(err, IpcError::Protocol(_) | IpcError::Io(_)));
        assert_eq!(
            fs::read(&regular_path).expect("regular file preserved"),
            b"keep me"
        );

        // Live primary rejects a second direct `start_server`.
        let sock_path = dir.path().join("live.sock");
        let ep = IpcEndpoint::at(sock_path.clone());
        let (guard, _rx) = start_server(&ep, DEFAULT_IPC_TIMEOUT).expect("bind live primary");
        let second = start_server(&ep, DEFAULT_IPC_TIMEOUT);
        assert!(
            matches!(second, Err(IpcError::Io(ref e)) if e.kind() == io::ErrorKind::AddrInUse),
            "second direct start_server must fail with AddrInUse"
        );
        drop(guard);
        assert!(!sock_path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn unix_concurrent_startup_stale_socket_race_has_single_winner() {
        use std::os::unix::net::UnixListener;
        use std::sync::{Arc, Barrier};

        let dir = TestTempDir::new("race");
        let sock_path = dir.path().join("ipc.sock");

        // Plant a stale socket.
        {
            let _stale = UnixListener::bind(&sock_path).expect("plant stale socket");
        }

        const WORKERS: usize = 4;
        let barrier = Arc::new(Barrier::new(WORKERS));
        let mut handles = Vec::with_capacity(WORKERS);

        for idx in 0..WORKERS {
            let barrier = Arc::clone(&barrier);
            let ep = IpcEndpoint::at(sock_path.clone());
            handles.push(std::thread::spawn(move || {
                let req = OpenRequest {
                    paths: vec![PathBuf::from(format!("/tmp/worker-{idx}"))],
                    focus: true,
                };
                barrier.wait();
                try_forward_or_start_server(&ep, &req, Duration::from_secs(2))
                    .expect("concurrent negotiation must succeed")
            }));
        }

        let mut primaries = Vec::new();
        let mut forwarded_count = 0usize;
        for handle in handles {
            match handle.join().expect("join worker") {
                SingleInstanceOutcome::Primary { guard, rx } => primaries.push((guard, rx)),
                SingleInstanceOutcome::Forwarded => forwarded_count += 1,
            }
        }

        assert_eq!(
            primaries.len(),
            1,
            "exactly one instance must become primary"
        );
        assert_eq!(
            forwarded_count,
            WORKERS - 1,
            "all other concurrent starters must forward cleanly"
        );

        let (guard, rx) = primaries.pop().expect("single primary");
        let mut received = Vec::new();
        for _ in 0..forwarded_count {
            received.push(rx.recv_blocking().expect("receive forwarded request"));
        }
        assert_eq!(received.len(), WORKERS - 1);

        drop(guard);
        assert!(!sock_path.exists());
    }

    #[test]
    fn tcp_direct_send_and_duplicate_start_server_check() {
        let dir = TestTempDir::new("tcp-direct");
        let lock_path = dir.path().join("ipc.lock");

        let (guard, rx) =
            tcp_ipc::start_server(&lock_path, DEFAULT_IPC_TIMEOUT).expect("start tcp server");

        let dup = tcp_ipc::start_server(&lock_path, DEFAULT_IPC_TIMEOUT);
        assert!(
            matches!(dup, Err(IpcError::Io(ref e)) if e.kind() == io::ErrorKind::AddrInUse),
            "second TCP start_server must detect live primary via PING"
        );

        let req = OpenRequest {
            paths: vec![PathBuf::from("README.md")],
            focus: false,
        };
        let resp =
            tcp_ipc::send_open_request(&lock_path, &req, DEFAULT_IPC_TIMEOUT).expect("tcp send");
        assert_eq!(resp, OpenResponse::ok());
        assert_eq!(rx.recv_blocking().expect("tcp recv"), req);

        drop(guard);
        assert!(!lock_path.exists());
    }

    #[test]
    fn startup_cli_targets_maps_dir_file_and_code_workspace() {
        let dir = TestTempDir::new("startup");
        let repo_dir = dir.path().join("my-repo");
        fs::create_dir_all(&repo_dir).expect("create repo dir");
        let file_path = repo_dir.join("main.rs");
        fs::write(&file_path, "fn main() {}\n").expect("create file");
        let code_ws = dir.path().join("sample.code-workspace");
        fs::write(&code_ws, "{}\n").expect("create code-workspace");

        // Regular file should use its parent directory as workspace root, never the file itself.
        let mut cfg = gitvein_config::AppConfig::default();
        let mut st = gitvein_config::AppSessionState::default();
        crate::apply_cli_targets_to_startup(std::slice::from_ref(&file_path), &mut cfg, &mut st);
        assert_eq!(cfg.workspaces.len(), 1);
        assert_eq!(
            cfg.workspaces[0].roots,
            vec![repo_dir.to_string_lossy().into_owned()]
        );
        assert!(cfg.workspaces[0].ephemeral);
        assert_eq!(
            st.active_workspace_id.as_deref(),
            Some(cfg.workspaces[0].id.as_str())
        );

        // Passing another file under the same workspace root reuses the existing workspace.
        let other_file = repo_dir.join("lib.rs");
        fs::write(&other_file, "pub fn x() {}\n").expect("create second file");
        crate::apply_cli_targets_to_startup(&[other_file], &mut cfg, &mut st);
        assert_eq!(cfg.workspaces.len(), 1);

        // Passing a `.code-workspace` creates an ephemeral code-workspace entry.
        crate::apply_cli_targets_to_startup(std::slice::from_ref(&code_ws), &mut cfg, &mut st);
        assert_eq!(cfg.workspaces.len(), 2);
        assert_eq!(
            cfg.workspaces[0].code_workspace.as_deref(),
            Some(code_ws.to_string_lossy().as_ref())
        );
        assert!(cfg.workspaces[0].roots.is_empty());
    }
}
