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
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, ErrorKind, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

/// Default timeout for forwarding an open request to an existing primary instance.
pub const DEFAULT_IPC_TIMEOUT: Duration = Duration::from_millis(500);

/// Maximum byte length for a single newline-delimited IPC message.
const MAX_IPC_LINE_BYTES: u64 = 64 * 1024;

/// Capacity of the `async_channel` delivering incoming IPC requests to GPUI.
const IPC_CHANNEL_CAPACITY: usize = 64;

/// Age after which a `.bind.lock` file is considered abandoned by a crashed starter.
const BIND_LOCK_STALE_AGE: Duration = Duration::from_secs(5);

/// Maximum time to wait for another starter to release `.bind.lock` before forcing recovery.
const BIND_LOCK_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(6);

/// Polling interval while waiting for `.bind.lock` to be released.
const BIND_LOCK_RETRY_DELAY: Duration = Duration::from_millis(5);

/// Exclusive filesystem lock serializing primary bind and stale-endpoint recovery
/// across concurrent starter processes/threads.
struct BindLockGuard {
    path: PathBuf,
    #[cfg(unix)]
    owner: Option<(u64, u64)>,
}

impl BindLockGuard {
    fn acquire(endpoint_path: &Path) -> io::Result<Self> {
        let lock_path = bind_lock_path(endpoint_path);
        let deadline = Instant::now() + BIND_LOCK_ACQUIRE_TIMEOUT;

        loop {
            match create_bind_lock_file(&lock_path) {
                Ok(guard) => return Ok(guard),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    if is_stale_lockfile(&lock_path) {
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        // Timed out waiting on a non-stale lockfile; clear once and retry.
                        let _ = fs::remove_file(&lock_path);
                        return create_bind_lock_file(&lock_path);
                    }
                    thread::sleep(BIND_LOCK_RETRY_DELAY);
                }
                #[cfg(windows)]
                Err(err) if err.kind() == ErrorKind::PermissionDenied => {
                    // On Windows, `CreateFileW(CREATE_NEW)` returns `ERROR_ACCESS_DENIED`
                    // when `.bind.lock` was just unlinked by another thread/process and is
                    // momentarily in NTFS delete-pending state.
                    if Instant::now() >= deadline {
                        return Err(err);
                    }
                    thread::sleep(BIND_LOCK_RETRY_DELAY);
                }
                Err(err) => return Err(err),
            }
        }
    }
}

impl Drop for BindLockGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some((expected_dev, expected_ino)) = self.owner {
            let matches = fs::symlink_metadata(&self.path)
                .map(|m| m.dev() == expected_dev && m.ino() == expected_ino)
                .unwrap_or(false);
            if !matches {
                return;
            }
        }
        let _ = fs::remove_file(&self.path);
    }
}

fn create_bind_lock_file(lock_path: &Path) -> io::Result<BindLockGuard> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    opts.mode(0o600);

    let file = opts.open(lock_path)?;
    #[cfg(unix)]
    let owner = file.metadata().ok().map(|m| (m.dev(), m.ino()));
    drop(file);

    Ok(BindLockGuard {
        path: lock_path.to_path_buf(),
        #[cfg(unix)]
        owner,
    })
}

fn bind_lock_path(endpoint_path: &Path) -> PathBuf {
    let mut os = endpoint_path.as_os_str().to_os_string();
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

/// Generates a cryptographically strong 128-bit random hex token directly from the OS CSPRNG
/// (`ProcessPrng` on Windows, `getrandom(2)` on Linux, `getentropy` on macOS).
#[cfg(any(windows, test))]
fn generate_token_hex_128() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|err| {
        io::Error::other(format!(
            "OS CSPRNG failed while generating IPC auth token: {err}"
        ))
    })?;
    let mut hex = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

#[cfg(unix)]
mod unix_ipc {
    use std::fs::{self, Permissions};
    use std::io::{self, BufReader, ErrorKind};
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use tracing::{debug, warn};

    use super::{
        deliver_request, read_bounded_line, write_json_line, BindLockGuard, GuardInner, IpcError,
        IpcServerGuard, OpenRequest, OpenResponse, SingleInstanceOutcome, IPC_CHANNEL_CAPACITY,
    };

    const MAX_BIND_ATTEMPTS: usize = 8;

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

        // Serialize ALL bind and stale-socket recovery attempts under `BindLockGuard`
        // so no concurrent starter can bind between stale-socket unlink and bind.
        let _bind_lock = BindLockGuard::acquire(socket_path)?;

        for attempt in 0..MAX_BIND_ATTEMPTS {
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

            // An entry already exists at `socket_path`: either a live primary is
            // listening or a crashed primary left a stale socket behind.
            match UnixStream::connect(socket_path) {
                Ok(stream) => return Ok(BindOrConnected::Connected(stream)),
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    // Socket vanished between bind and connect; retry bind.
                    continue;
                }
                Err(err) if err.kind() == ErrorKind::ConnectionRefused => {
                    let meta = match fs::symlink_metadata(socket_path) {
                        Ok(meta) => meta,
                        Err(meta_err) if meta_err.kind() == ErrorKind::NotFound => continue,
                        Err(meta_err) => return Err(IpcError::Io(meta_err)),
                    };
                    if !meta.file_type().is_socket() {
                        return Err(IpcError::Protocol(format!(
                            "refusing to remove non-socket path at {}",
                            socket_path.display()
                        )));
                    }
                    debug!(
                        path = %socket_path.display(),
                        attempt,
                        "removing stale Unix IPC socket after ConnectionRefused"
                    );
                    if let Err(rm_err) = fs::remove_file(socket_path) {
                        if rm_err.kind() != ErrorKind::NotFound {
                            return Err(IpcError::Io(rm_err));
                        }
                    }
                }
                Err(err) => return Err(IpcError::Io(err)),
            }
        }

        // Final fallback: if another instance won on the last iteration, connect to it.
        match UnixStream::connect(socket_path) {
            Ok(stream) => Ok(BindOrConnected::Connected(stream)),
            Err(err) => Err(IpcError::Io(err)),
        }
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
        write_json_line, BindLockGuard, GuardInner, IpcError, IpcServerGuard, OpenRequest,
        OpenResponse, SingleInstanceOutcome, IPC_CHANNEL_CAPACITY,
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

        let mut last_err = None;
        for attempt in 0..40 {
            match fs::rename(&tmp_path, lockfile_path) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    last_err = Some(err);
                    // On Windows, `rename` can fail with `PermissionDenied` or `AlreadyExists`
                    // if another starter is concurrently reading the old lockfile on the
                    // lock-free fast path or the destination is briefly delete-pending.
                    let _ = fs::remove_file(lockfile_path);
                    if attempt < 39 {
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        }
        let _ = fs::remove_file(&tmp_path);
        Err(last_err.unwrap_or_else(|| io::Error::other("failed to replace IPC lockfile")))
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

        // Authenticate with the 128-bit hex token and send the JSON command in a single write
        // so the server cannot close the socket between lines and trigger EPIPE.
        let encoded = serde_json::to_string(request)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let mut payload =
            Vec::with_capacity(AUTH_PREFIX.len() + lock.token.len() + 1 + encoded.len() + 1);
        payload.extend_from_slice(AUTH_PREFIX.as_bytes());
        payload.extend_from_slice(lock.token.as_bytes());
        payload.push(b'\n');
        payload.extend_from_slice(encoded.as_bytes());
        payload.push(b'\n');

        let write_err = match stream.write_all(&payload).and_then(|()| stream.flush()) {
            Ok(()) => None,
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::BrokenPipe
                        | ErrorKind::ConnectionReset
                        | ErrorKind::ConnectionAborted
                ) =>
            {
                // The server may reject invalid auth and close the socket before the write
                // completes; try reading its JSON error response before reporting the I/O error.
                Some(err)
            }
            Err(err) => return Err(IpcError::Io(err)),
        };

        let mut reader = BufReader::new(stream);
        match read_bounded_line(&mut reader) {
            Ok(Some(line)) => serde_json::from_str::<OpenResponse>(line.trim())
                .map_err(|err| IpcError::Protocol(format!("invalid JSON response: {err}"))),
            Ok(None) => {
                if let Some(err) = write_err {
                    Err(IpcError::Io(err))
                } else {
                    Err(IpcError::Protocol(
                        "primary instance closed TCP IPC connection without a response".to_string(),
                    ))
                }
            }
            Err(err) => Err(IpcError::Io(write_err.unwrap_or(err))),
        }
    }

    #[cfg(test)]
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

    fn ensure_lockfile_parent_dir(lockfile_path: &Path) -> io::Result<()> {
        if let Some(parent) = lockfile_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        Ok(())
    }

    fn bind_and_write_lockfile_locked(
        lockfile_path: &Path,
        io_timeout: Duration,
    ) -> Result<(IpcServerGuard, async_channel::Receiver<OpenRequest>), IpcError> {
        let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))?;
        let port = listener.local_addr()?.port();
        let token = generate_token_hex_128()?;
        let lock = LockFileData {
            port,
            token: token.clone(),
        };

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

        // Publish lockfile only after the accept thread is spawned; if writing fails,
        // `guard` drops cleanly and stops the background listener thread.
        write_lockfile_atomic(lockfile_path, &lock)?;

        Ok((guard, rx))
    }

    #[cfg(test)]
    pub(super) fn start_server(
        lockfile_path: &Path,
        io_timeout: Duration,
    ) -> Result<(IpcServerGuard, async_channel::Receiver<OpenRequest>), IpcError> {
        ensure_lockfile_parent_dir(lockfile_path)?;
        let _bind_lock = BindLockGuard::acquire(lockfile_path)?;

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

        bind_and_write_lockfile_locked(lockfile_path, io_timeout)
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
        // Lock-free fast path when an active primary is already listening.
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
                    // Unauthorized means port was likely recycled or token stale; fall through to serialized recovery.
                }
                Err(_) => {
                    // Connection refused / timed out / invalid protocol: stale lockfile.
                }
            }
        }

        // Serialize stale-lockfile recovery, primary bind, and lockfile publication so
        // concurrent starters elect a single primary and losers forward cleanly to it.
        ensure_lockfile_parent_dir(lockfile_path)?;
        let _bind_lock = BindLockGuard::acquire(lockfile_path)?;

        if let Ok(existing) = read_lockfile(lockfile_path) {
            match send_with_lock(&existing, request, timeout) {
                Ok(response) if response.ok => return Ok(SingleInstanceOutcome::Forwarded),
                Ok(response) if response.error.as_deref() != Some("unauthorized") => {
                    return Err(IpcError::Rejected(
                        response
                            .error
                            .unwrap_or_else(|| "unknown error".to_string()),
                    ));
                }
                Ok(_) | Err(_) => {
                    debug!(
                        path = %lockfile_path.display(),
                        "recovering stale TCP IPC lockfile"
                    );
                }
            }
        }

        let (guard, rx) = bind_and_write_lockfile_locked(lockfile_path, timeout)?;
        Ok(SingleInstanceOutcome::Primary { guard, rx })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse_cli_args, CliAction, CliParseError};
    use std::fs;
    use std::io::BufReader;
    use std::sync::atomic::{AtomicU64, Ordering};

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
            bad_stream
                .set_write_timeout(Some(DEFAULT_IPC_TIMEOUT))
                .expect("set write timeout");
            let encoded = serde_json::to_string(&initial_req).expect("serialize cmd");
            let payload = format!("AUTH 00000000000000000000000000000000\n{encoded}\n");
            if let Err(err) = bad_stream
                .write_all(payload.as_bytes())
                .and_then(|()| bad_stream.flush())
            {
                assert!(
                    matches!(
                        err.kind(),
                        io::ErrorKind::BrokenPipe
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                    ),
                    "unexpected write error: {err}"
                );
            }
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
        let t1 = generate_token_hex_128().expect("OS CSPRNG token 1");
        let t2 = generate_token_hex_128().expect("OS CSPRNG token 2");
        assert_eq!(t1.len(), 32);
        assert_eq!(t2.len(), 32);
        assert!(t1
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
        assert!(t2
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
        assert_ne!(t1, "0".repeat(32));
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

        const ROUNDS: usize = 10;
        const WORKERS: usize = 6;

        for round in 0..ROUNDS {
            let dir = TestTempDir::new("race");
            let sock_path = dir.path().join("ipc.sock");

            // Alternate stale-socket recovery rounds with cold-start rounds (no socket yet).
            if round % 2 == 0 {
                let _stale = UnixListener::bind(&sock_path).expect("plant stale socket");
            }

            let barrier = Arc::new(Barrier::new(WORKERS));
            let mut handles = Vec::with_capacity(WORKERS);

            for idx in 0..WORKERS {
                let barrier = Arc::clone(&barrier);
                let ep = IpcEndpoint::at(sock_path.clone());
                handles.push(std::thread::spawn(move || {
                    let req = OpenRequest {
                        paths: vec![PathBuf::from(format!("/tmp/round-{round}-worker-{idx}"))],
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
                "round {round}: exactly one instance must become primary"
            );
            assert_eq!(
                forwarded_count,
                WORKERS - 1,
                "round {round}: all other concurrent starters must forward cleanly"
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
    }

    #[test]
    fn tcp_concurrent_startup_stale_lockfile_race_has_single_winner() {
        use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
        use std::sync::{Arc, Barrier};

        const ROUNDS: usize = 10;
        const WORKERS: usize = 6;

        for round in 0..ROUNDS {
            let dir = TestTempDir::new("tcp-race");
            let lock_path = dir.path().join("ipc.lock");

            // Alternate stale-lockfile recovery rounds with cold-start rounds.
            if round % 2 == 0 {
                let closed_port = {
                    let listener =
                        TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
                            .expect("bind ephemeral port");
                    listener.local_addr().expect("local addr").port()
                };
                let stale_lock = tcp_ipc::LockFileData {
                    port: closed_port,
                    token: "fedcba9876543210fedcba9876543210".to_string(),
                };
                fs::write(
                    &lock_path,
                    serde_json::to_string(&stale_lock).expect("serialize stale lock"),
                )
                .expect("write stale lock");
            }

            let barrier = Arc::new(Barrier::new(WORKERS));
            let mut handles = Vec::with_capacity(WORKERS);

            for idx in 0..WORKERS {
                let barrier = Arc::clone(&barrier);
                let lock_path = lock_path.clone();
                handles.push(std::thread::spawn(move || {
                    let req = OpenRequest {
                        paths: vec![PathBuf::from(format!(
                            "/tmp/tcp-round-{round}-worker-{idx}"
                        ))],
                        focus: true,
                    };
                    barrier.wait();
                    tcp_ipc::try_forward_or_start_server(&lock_path, &req, Duration::from_secs(2))
                        .expect("concurrent TCP negotiation must succeed")
                }));
            }

            let mut primaries = Vec::new();
            let mut forwarded_count = 0usize;
            for handle in handles {
                match handle.join().expect("join TCP worker") {
                    SingleInstanceOutcome::Primary { guard, rx } => primaries.push((guard, rx)),
                    SingleInstanceOutcome::Forwarded => forwarded_count += 1,
                }
            }

            assert_eq!(
                primaries.len(),
                1,
                "round {round}: exactly one TCP instance must become primary"
            );
            assert_eq!(
                forwarded_count,
                WORKERS - 1,
                "round {round}: all other concurrent TCP starters must forward cleanly"
            );

            let (guard, rx) = primaries.pop().expect("single TCP primary");
            let mut received = Vec::new();
            for _ in 0..forwarded_count {
                received.push(rx.recv_blocking().expect("receive forwarded TCP request"));
            }
            assert_eq!(received.len(), WORKERS - 1);

            drop(guard);
            assert!(!lock_path.exists());
        }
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

        // Case-insensitive `.CODE-WORKSPACE` extension is recognized consistently.
        let upper_code_ws = dir.path().join("UPPER.CODE-WORKSPACE");
        fs::write(&upper_code_ws, "{}\n").expect("create uppercase code-workspace");
        crate::apply_cli_targets_to_startup(
            std::slice::from_ref(&upper_code_ws),
            &mut cfg,
            &mut st,
        );
        assert_eq!(cfg.workspaces.len(), 3);
        assert_eq!(
            cfg.workspaces[0].code_workspace.as_deref(),
            Some(upper_code_ws.to_string_lossy().as_ref())
        );
        assert!(cfg.workspaces[0].roots.is_empty());
    }

    #[test]
    fn release_ipc_guard_on_drop_shuts_down_server_so_next_primary_can_bind() {
        let dir = TestTempDir::new("release-on-drop");
        let ep = IpcEndpoint::at(dir.path().join("ipc.sock"));
        let init_req = OpenRequest {
            paths: Vec::new(),
            focus: true,
        };

        let (guard, rx) = match try_forward_or_start_server(&ep, &init_req, DEFAULT_IPC_TIMEOUT)
            .expect("first bind")
        {
            SingleInstanceOutcome::Primary { guard, rx } => (guard, rx),
            SingleInstanceOutcome::Forwarded => panic!("expected primary"),
        };

        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(guard)));
        {
            let _task_release = crate::ReleaseIpcGuardOnDrop(std::sync::Arc::clone(&slot));
            drop(rx);
            // Leaving scope simulates main window close / IPC receive task exit.
        }

        // Guard was released promptly: endpoint is gone and a new instance binds cleanly
        // instead of hitting "primary instance is shutting down".
        assert!(!ep.path.exists());
        match try_forward_or_start_server(&ep, &init_req, DEFAULT_IPC_TIMEOUT)
            .expect("second bind after window close")
        {
            SingleInstanceOutcome::Primary { guard: g2, .. } => drop(g2),
            SingleInstanceOutcome::Forwarded => {
                panic!("expected new primary after previous guard released")
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn release_ipc_guard_closes_rx_promptly_and_bounds_stalled_client_shutdown() {
        let dir = TestTempDir::new("stalled-client-shutdown");
        let ep = IpcEndpoint::at(dir.path().join("ipc.sock"));
        let short_timeout = Duration::from_millis(80);
        let (guard, rx) = start_server(&ep, short_timeout).expect("start server");

        // Hold an open connection without writing a newline (simulates a stalled peer).
        let _stalled_peer =
            std::os::unix::net::UnixStream::connect(&ep.path).expect("connect stalled peer");
        thread::sleep(Duration::from_millis(15));

        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(guard)));
        let t0 = Instant::now();
        crate::release_ipc_guard(&slot);
        let elapsed = t0.elapsed();

        // Repeated calls are idempotent no-ops and never deadlock.
        crate::release_ipc_guard(&slot);

        // Shutdown completed within a tight multiple of `short_timeout` (not hanging),
        // the socket was unlinked, and the receiver channel closed so any awaiting IPC task exits.
        assert!(
            elapsed < Duration::from_millis(800),
            "IPC shutdown took too long under stalled client: {elapsed:?}"
        );
        assert!(!ep.path.exists());
        assert!(rx.recv_blocking().is_err());
    }
}
