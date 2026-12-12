//! Guest role: a local address (`127.0.0.1` only) that leads to the host's world.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hermes_core::{Localize, Message};
use iroh::Endpoint;
use iroh::endpoint::{Connection, ConnectionError};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::error::TunnelError;
use crate::forward::splice;
use crate::node::{ShareNode, lock};
use crate::peer::{PathKind, PeerId, sample_path};
use crate::protocol::{self, CloseCode, Hello, RejectReason, Reply, STREAM_TCP};
use crate::ticket::Ticket;

/// Minecraft's default port: the address `localhost` alone points to it.
pub const DEFAULT_GUEST_PORT: u16 = 25565;
/// Ports tried after the requested one is busy.
const PORT_FALLBACKS: u16 = 10;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RECONNECTS: u32 = 5;
const MONITOR_INTERVAL: Duration = Duration::from_secs(1);

pub struct GuestOptions {
    pub ticket: Ticket,
    pub nickname: String,
    /// Requested local port; `None` = [`DEFAULT_GUEST_PORT`]. A busy port falls back to the
    /// next free one.
    pub local_port: Option<u16>,
}

/// Why a guest session ended for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestFailure {
    /// The code is wrong or was replaced by a new one.
    InvalidCode,
    Blocked,
    Declined,
    Kicked,
    HostStopped,
    /// The host's Hermes is running but not sharing a world.
    NotHosting,
    /// The host could not be reached after every retry.
    HostUnreachable,
    /// The host runs an incompatible version.
    Protocol,
}

impl Localize for GuestFailure {
    fn message(&self) -> Message {
        Message::new(match self {
            GuestFailure::InvalidCode => "tunnel-guest-invalid-code",
            GuestFailure::Blocked | GuestFailure::Declined => "tunnel-guest-refused",
            GuestFailure::Kicked => "tunnel-guest-kicked",
            GuestFailure::HostStopped => "tunnel-guest-host-stopped",
            GuestFailure::NotHosting => "tunnel-guest-not-hosting",
            GuestFailure::HostUnreachable => "tunnel-guest-unreachable",
            GuestFailure::Protocol => "tunnel-guest-protocol",
        })
    }
}

impl From<RejectReason> for GuestFailure {
    fn from(r: RejectReason) -> Self {
        match r {
            RejectReason::BadSecret => GuestFailure::InvalidCode,
            RejectReason::Blocked => GuestFailure::Blocked,
            RejectReason::Declined => GuestFailure::Declined,
            RejectReason::NotHosting => GuestFailure::NotHosting,
            RejectReason::BadRequest => GuestFailure::Protocol,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuestPhase {
    Connecting,
    AwaitingApproval,
    Connected,
    /// The connection dropped (or the first attempt failed); retrying.
    Reconnecting {
        attempt: u32,
        max_attempts: u32,
        retry_in: Duration,
    },
    Failed(GuestFailure),
    /// Disconnected by the user (or replaced by another connection of this PC).
    Closed,
}

impl GuestPhase {
    pub fn is_finished(&self) -> bool {
        matches!(self, GuestPhase::Failed(_) | GuestPhase::Closed)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GuestSnapshot {
    pub phase: GuestPhase,
    /// Where the game connects (`127.0.0.1:port`).
    pub local_addr: SocketAddr,
    /// The requested port was busy: `local_addr` uses another one.
    pub port_fallback: bool,
    pub host: PeerId,
    pub path: PathKind,
    pub rtt: Option<Duration>,
    pub connected_since: Option<Instant>,
    pub game_connections: usize,
}

struct GuestShared {
    tx: watch::Sender<GuestSnapshot>,
    current: Mutex<Option<Connection>>,
    game: AtomicUsize,
}

impl GuestShared {
    fn update(&self, f: impl FnOnce(&mut GuestSnapshot)) {
        self.tx.send_modify(|s| {
            f(s);
            s.game_connections = self.game.load(Ordering::Relaxed);
        });
    }

    fn set_phase(&self, phase: GuestPhase) {
        self.update(|s| {
            if phase != GuestPhase::Connected {
                s.path = PathKind::Unknown;
                s.rtt = None;
                s.connected_since = None;
            }
            s.phase = phase;
        });
    }
}

/// A guest connection. Dropping it disconnects.
pub struct GuestSession {
    shared: Arc<GuestShared>,
    rx: watch::Receiver<GuestSnapshot>,
    tasks: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for GuestSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuestSession").field("local_addr", &self.rx.borrow().local_addr).finish_non_exhaustive()
    }
}

async fn bind_local(requested: u16) -> Result<(TcpListener, bool), TunnelError> {
    let mut last = None;
    let candidates = (0..=PORT_FALLBACKS).filter_map(|i| requested.checked_add(i)).chain(std::iter::once(0));
    for (i, port) in candidates.enumerate() {
        match TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).await {
            Ok(l) => return Ok((l, i > 0)),
            Err(e) => last = Some(e),
        }
    }
    Err(last.map_or(TunnelError::NoLocalPort, TunnelError::Listen))
}

impl ShareNode {
    /// Opens the local listener and starts connecting to the host in the background.
    pub async fn join(&self, opts: GuestOptions) -> Result<GuestSession, TunnelError> {
        let (listener, port_fallback) = bind_local(opts.local_port.unwrap_or(DEFAULT_GUEST_PORT)).await?;
        let local_addr = listener.local_addr().map_err(TunnelError::Listen)?;
        let (tx, rx) = watch::channel(GuestSnapshot {
            phase: GuestPhase::Connecting,
            local_addr,
            port_fallback,
            host: opts.ticket.host,
            path: PathKind::Unknown,
            rtt: None,
            connected_since: None,
            game_connections: 0,
        });
        let shared = Arc::new(GuestShared { tx, current: Mutex::new(None), game: AtomicUsize::new(0) });
        let nickname = protocol::validate_nickname(&opts.nickname).unwrap_or_else(|| "Player".to_owned());
        let run = tokio::spawn(run(self.inner.endpoint.clone(), opts.ticket, nickname, shared.clone()));
        let accept = tokio::spawn(accept_local(listener, shared.clone()));
        tracing::info!(%local_addr, "share world: joining");
        Ok(GuestSession { shared, rx, tasks: vec![run, accept] })
    }
}

impl GuestSession {
    pub fn subscribe(&self) -> watch::Receiver<GuestSnapshot> {
        self.rx.clone()
    }

    pub fn snapshot(&self) -> GuestSnapshot {
        self.rx.borrow().clone()
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.rx.borrow().local_addr
    }

    /// Closes the connection and the local address.
    pub fn disconnect(&mut self) {
        for t in self.tasks.drain(..) {
            t.abort();
        }
        if let Some(conn) = lock(&self.shared.current).take() {
            conn.close(CloseCode::Normal.code(), b"bye");
        }
        if !self.rx.borrow().phase.is_finished() {
            self.shared.set_phase(GuestPhase::Closed);
        }
    }
}

impl Drop for GuestSession {
    fn drop(&mut self) {
        self.disconnect();
    }
}

enum Attempt {
    Fatal(GuestPhase),
    Retry,
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(1u64 << attempt.saturating_sub(1).min(4))
}

async fn run(endpoint: Endpoint, ticket: Ticket, nickname: String, shared: Arc<GuestShared>) {
    let mut attempt: u32 = 0;
    loop {
        match connect_once(&endpoint, &ticket, &nickname, &shared).await {
            Ok(conn) => {
                attempt = 0;
                *lock(&shared.current) = Some(conn.clone());
                let (path, rtt) = sample_path(&conn);
                shared.update(|s| {
                    s.phase = GuestPhase::Connected;
                    s.path = path;
                    s.rtt = rtt;
                    s.connected_since = Some(Instant::now());
                });
                tracing::info!("share world: connected to the host");
                let reason = monitor(&conn, &shared).await;
                lock(&shared.current).take();
                match classify_close(&reason) {
                    Attempt::Fatal(phase) => {
                        tracing::info!(?phase, "share world: connection ended");
                        shared.set_phase(phase);
                        return;
                    }
                    Attempt::Retry => tracing::info!(error = %reason, "share world: connection lost, reconnecting"),
                }
            }
            Err(Attempt::Fatal(phase)) => {
                shared.set_phase(phase);
                return;
            }
            Err(Attempt::Retry) => {}
        }
        attempt += 1;
        if attempt > MAX_RECONNECTS {
            shared.set_phase(GuestPhase::Failed(GuestFailure::HostUnreachable));
            return;
        }
        let retry_in = backoff(attempt);
        shared.set_phase(GuestPhase::Reconnecting { attempt, max_attempts: MAX_RECONNECTS, retry_in });
        tokio::time::sleep(retry_in).await;
    }
}

fn classify_close(e: &ConnectionError) -> Attempt {
    match e {
        ConnectionError::ApplicationClosed(close) => match CloseCode::from_code(close.error_code) {
            Some(CloseCode::Kicked) => Attempt::Fatal(GuestPhase::Failed(GuestFailure::Kicked)),
            Some(CloseCode::Blocked) => Attempt::Fatal(GuestPhase::Failed(GuestFailure::Blocked)),
            Some(CloseCode::HostStopped) => Attempt::Fatal(GuestPhase::Failed(GuestFailure::HostStopped)),
            Some(CloseCode::Replaced) => Attempt::Fatal(GuestPhase::Closed),
            Some(CloseCode::Rejected) => Attempt::Fatal(GuestPhase::Failed(GuestFailure::InvalidCode)),
            Some(CloseCode::Normal) | None => Attempt::Retry,
        },
        ConnectionError::LocallyClosed => Attempt::Fatal(GuestPhase::Closed),
        ConnectionError::VersionMismatch => Attempt::Fatal(GuestPhase::Failed(GuestFailure::Protocol)),
        _ => Attempt::Retry,
    }
}

async fn connect_once(
    endpoint: &Endpoint,
    ticket: &Ticket,
    nickname: &str,
    shared: &GuestShared,
) -> Result<Connection, Attempt> {
    let conn =
        match tokio::time::timeout(CONNECT_TIMEOUT, endpoint.connect(ticket.endpoint_addr(), protocol::ALPN)).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                tracing::debug!(error = %e, "share world: connect failed");
                return Err(Attempt::Retry);
            }
            Err(_) => return Err(Attempt::Retry),
        };
    let Ok((mut send, mut recv)) = conn.open_bi().await else {
        return Err(Attempt::Retry);
    };
    let hello = Hello { secret: *ticket.secret.as_bytes(), nickname: nickname.to_owned() };
    if protocol::write_hello(&mut send, &hello).await.is_err() {
        return Err(close_reason(&conn).await);
    }
    let mut reply = match protocol::read_reply(&mut recv).await {
        Ok(r) => r,
        Err(_) => return Err(close_reason(&conn).await),
    };
    if reply == Reply::Pending {
        shared.set_phase(GuestPhase::AwaitingApproval);
        reply = match protocol::read_reply(&mut recv).await {
            Ok(r) => r,
            Err(_) => return Err(close_reason(&conn).await),
        };
    }
    match reply {
        Reply::Accepted => {
            // The control stream stays open while connected; the host never reads it again.
            tokio::spawn(async move {
                let _keep = (send, recv);
                std::future::pending::<()>().await;
            });
            Ok(conn)
        }
        Reply::Rejected(reason) => {
            conn.close(CloseCode::Normal.code(), b"refused");
            Err(Attempt::Fatal(GuestPhase::Failed(reason.into())))
        }
        Reply::Pending => Err(Attempt::Fatal(GuestPhase::Failed(GuestFailure::Protocol))),
    }
}

/// The reason the host closed a connection during the handshake.
async fn close_reason(conn: &Connection) -> Attempt {
    match tokio::time::timeout(Duration::from_secs(2), conn.closed()).await {
        Ok(e) => classify_close(&e),
        Err(_) => {
            conn.close(CloseCode::Normal.code(), b"handshake failed");
            Attempt::Retry
        }
    }
}

async fn monitor(conn: &Connection, shared: &GuestShared) -> ConnectionError {
    loop {
        tokio::select! {
            e = conn.closed() => return e,
            _ = tokio::time::sleep(MONITOR_INTERVAL) => {
                let (path, rtt) = sample_path(conn);
                shared.update(|s| {
                    s.path = path;
                    s.rtt = rtt;
                });
            }
        }
    }
}

async fn accept_local(listener: TcpListener, shared: Arc<GuestShared>) {
    let mut forwards: Vec<JoinHandle<()>> = Vec::new();
    loop {
        let Ok((tcp, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let conn = lock(&shared.current).clone();
        // Not connected (yet): the game sees a refused connection and can retry.
        let Some(conn) = conn else { continue };
        let shared = shared.clone();
        forwards.retain(|t| !t.is_finished());
        forwards.push(tokio::spawn(async move {
            let Ok((mut send, recv)) = conn.open_bi().await else { return };
            if send.write_all(&[STREAM_TCP]).await.is_err() {
                return;
            }
            shared.game.fetch_add(1, Ordering::Relaxed);
            shared.update(|_| {});
            splice(tcp, send, recv).await;
            shared.game.fetch_sub(1, Ordering::Relaxed);
            shared.update(|_| {});
        }));
    }
}
