//! Host role: shares a world opened to LAN on this PC.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use iroh::TransportAddr;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use crate::blocklist::{BlockedPeer, Blocklist};
use crate::error::TunnelError;
use crate::forward::splice;
use crate::node::{NodeInner, RelayState, ShareNode, lock};
use crate::peer::{PathKind, PeerId, sample_path};
use crate::protocol::{self, CloseCode, HELLO_TIMEOUT, RejectReason, Reply, STREAM_TCP};
use crate::ticket::{InviteSecret, Ticket};

/// A pending request expires after this long without an answer.
const PENDING_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Time a refused guest has to read the refusal before the connection is closed.
const LINGER: Duration = Duration::from_secs(5);
const WORLD_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const MONITOR_INTERVAL: Duration = Duration::from_secs(1);

pub struct HostOptions {
    /// Port of the world opened to LAN (on `127.0.0.1`).
    pub lan_port: u16,
    pub secret: InviteSecret,
    pub manual_approval: bool,
    pub blocklist: Arc<Mutex<Blocklist>>,
    /// Address hints written into the ticket (empty in production: see [`Ticket`]).
    pub ticket_addrs: Vec<TransportAddr>,
}

/// A connected guest.
#[derive(Debug, Clone, PartialEq)]
pub struct PeerInfo {
    pub id: PeerId,
    pub nickname: String,
    pub path: PathKind,
    pub rtt: Option<Duration>,
    pub connected_at: Instant,
    /// Open Minecraft connections through the tunnel.
    pub game_connections: usize,
}

/// A guest waiting for approval.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingPeer {
    pub id: PeerId,
    pub nickname: String,
    pub path: PathKind,
    pub requested_at: Instant,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostSnapshot {
    pub ticket: Ticket,
    pub lan_port: u16,
    pub manual_approval: bool,
    /// Ordered by connection time.
    pub peers: Vec<PeerInfo>,
    /// Ordered by request time.
    pub pending: Vec<PendingPeer>,
    /// `false` after a guest connection could not reach the world (closed or port changed).
    pub world_reachable: bool,
    pub relay: RelayState,
    pub started_at: Instant,
    pub stopped: bool,
}

struct PeerEntry {
    conn: Connection,
    nickname: String,
    connected_at: Instant,
    game: Arc<AtomicUsize>,
    path: PathKind,
    rtt: Option<Duration>,
}

struct PendingEntry {
    conn: Connection,
    nickname: String,
    requested_at: Instant,
    path: PathKind,
    decide: Option<oneshot::Sender<bool>>,
}

struct HostState {
    secret: InviteSecret,
    lan_port: u16,
    manual: bool,
    peers: HashMap<PeerId, PeerEntry>,
    pending: HashMap<PeerId, PendingEntry>,
    world_reachable: bool,
    stopped: bool,
}

pub(crate) struct HostShared {
    node: Weak<NodeInner>,
    node_id: PeerId,
    ticket_addrs: Vec<TransportAddr>,
    started_at: Instant,
    state: Mutex<HostState>,
    blocklist: Arc<Mutex<Blocklist>>,
    tx: watch::Sender<HostSnapshot>,
}

impl HostShared {
    fn snapshot(&self, st: &HostState) -> HostSnapshot {
        let mut peers: Vec<PeerInfo> = st
            .peers
            .iter()
            .map(|(id, p)| PeerInfo {
                id: *id,
                nickname: p.nickname.clone(),
                path: p.path,
                rtt: p.rtt,
                connected_at: p.connected_at,
                game_connections: p.game.load(Ordering::Relaxed),
            })
            .collect();
        peers.sort_by_key(|p| p.connected_at);
        let mut pending: Vec<PendingPeer> = st
            .pending
            .iter()
            .map(|(id, p)| PendingPeer {
                id: *id,
                nickname: p.nickname.clone(),
                path: p.path,
                requested_at: p.requested_at,
            })
            .collect();
        pending.sort_by_key(|p| p.requested_at);
        HostSnapshot {
            ticket: Ticket::new(self.node_id, st.secret.clone()).with_addrs(self.ticket_addrs.iter().cloned()),
            lan_port: st.lan_port,
            manual_approval: st.manual,
            peers,
            pending,
            world_reachable: st.world_reachable,
            relay: self.node.upgrade().map_or(RelayState::Unavailable, |n| n.relay_state()),
            started_at: self.started_at,
            stopped: st.stopped,
        }
    }

    fn publish(&self) {
        let snap = {
            let st = lock(&self.state);
            self.snapshot(&st)
        };
        self.tx.send_replace(snap);
    }

    fn is_blocked(&self, id: &PeerId) -> bool {
        lock(&self.blocklist).contains(id)
    }

    /// Closes every connection; idempotent.
    pub(crate) fn stop(&self) {
        {
            let mut st = lock(&self.state);
            if st.stopped {
                return;
            }
            st.stopped = true;
            for (_, p) in st.peers.drain() {
                p.conn.close(CloseCode::HostStopped.code(), b"host stopped sharing");
            }
            for (_, p) in st.pending.drain() {
                p.conn.close(CloseCode::HostStopped.code(), b"host stopped sharing");
            }
        }
        if let Some(node) = self.node.upgrade() {
            let mut slot = lock(&node.host);
            if slot.as_ref().is_some_and(|h| std::ptr::eq(Arc::as_ptr(h), self)) {
                *slot = None;
            }
        }
        self.publish();
    }

    pub(crate) async fn handle_connection(self: Arc<Self>, conn: Connection) {
        let peer = PeerId(conn.remote_id());
        if self.is_blocked(&peer) {
            tracing::info!(peer = %peer.short(), "share world: refused blocked peer");
            refuse(conn, RejectReason::Blocked).await;
            return;
        }
        let Ok(Ok((mut send, mut recv))) = tokio::time::timeout(HELLO_TIMEOUT, conn.accept_bi()).await else {
            conn.close(CloseCode::Rejected.code(), b"no hello");
            return;
        };
        let hello = match tokio::time::timeout(HELLO_TIMEOUT, protocol::read_hello(&mut recv)).await {
            Ok(Ok(h)) => h,
            _ => {
                let _ = protocol::write_reply(&mut send, Reply::Rejected(RejectReason::BadRequest)).await;
                linger_close(&conn, &mut send).await;
                return;
            }
        };
        let (secret_ok, manual, stopped) = {
            let st = lock(&self.state);
            (st.secret.matches(&hello.secret), st.manual, st.stopped)
        };
        if stopped {
            let _ = protocol::write_reply(&mut send, Reply::Rejected(RejectReason::NotHosting)).await;
            linger_close(&conn, &mut send).await;
            return;
        }
        if !secret_ok {
            tracing::info!(peer = %peer.short(), "share world: refused peer with an outdated or wrong code");
            let _ = protocol::write_reply(&mut send, Reply::Rejected(RejectReason::BadSecret)).await;
            linger_close(&conn, &mut send).await;
            return;
        }

        if manual {
            let (decide_tx, decide_rx) = oneshot::channel();
            {
                let mut st = lock(&self.state);
                if let Some(old) = st.pending.insert(
                    peer,
                    PendingEntry {
                        conn: conn.clone(),
                        nickname: hello.nickname.clone(),
                        requested_at: Instant::now(),
                        path: sample_path(&conn).0,
                        decide: Some(decide_tx),
                    },
                ) {
                    old.conn.close(CloseCode::Replaced.code(), b"replaced");
                }
            }
            self.publish();
            if protocol::write_reply(&mut send, Reply::Pending).await.is_err() {
                self.remove_pending(&peer, &conn);
                return;
            }
            let approved = tokio::select! {
                d = decide_rx => d.unwrap_or(false),
                _ = conn.closed() => {
                    self.remove_pending(&peer, &conn);
                    return;
                }
                _ = tokio::time::sleep(PENDING_TIMEOUT) => false,
            };
            self.remove_pending(&peer, &conn);
            if !approved || self.is_blocked(&peer) {
                let reason = if self.is_blocked(&peer) { RejectReason::Blocked } else { RejectReason::Declined };
                let _ = protocol::write_reply(&mut send, Reply::Rejected(reason)).await;
                linger_close(&conn, &mut send).await;
                return;
            }
        }

        if protocol::write_reply(&mut send, Reply::Accepted).await.is_err() {
            return;
        }
        let game = Arc::new(AtomicUsize::new(0));
        {
            let mut st = lock(&self.state);
            if st.stopped {
                conn.close(CloseCode::HostStopped.code(), b"host stopped sharing");
                return;
            }
            let (path, rtt) = sample_path(&conn);
            let entry = PeerEntry {
                conn: conn.clone(),
                nickname: hello.nickname.clone(),
                connected_at: Instant::now(),
                game: game.clone(),
                path,
                rtt,
            };
            if let Some(old) = st.peers.insert(peer, entry) {
                old.conn.close(CloseCode::Replaced.code(), b"replaced");
            }
        }
        tracing::info!(peer = %peer.short(), "share world: guest connected");
        self.publish();

        // Keep the control stream open for the connection's lifetime.
        let _control = (send, recv);
        let mut forwards: Vec<JoinHandle<()>> = Vec::new();
        while let Ok((s, r)) = conn.accept_bi().await {
            forwards.retain(|t| !t.is_finished());
            forwards.push(tokio::spawn(self.clone().forward_to_world(game.clone(), s, r)));
        }
        for t in forwards {
            t.abort();
        }
        {
            let mut st = lock(&self.state);
            if st.peers.get(&peer).is_some_and(|p| p.conn.stable_id() == conn.stable_id()) {
                st.peers.remove(&peer);
            }
        }
        tracing::info!(peer = %peer.short(), "share world: guest disconnected");
        self.publish();
    }

    fn remove_pending(&self, peer: &PeerId, conn: &Connection) {
        let removed = {
            let mut st = lock(&self.state);
            if st.pending.get(peer).is_some_and(|p| p.conn.stable_id() == conn.stable_id()) {
                st.pending.remove(peer);
                true
            } else {
                false
            }
        };
        if removed {
            self.publish();
        }
    }

    async fn forward_to_world(self: Arc<Self>, game: Arc<AtomicUsize>, mut send: SendStream, mut recv: RecvStream) {
        match tokio::time::timeout(HELLO_TIMEOUT, recv.read_u8()).await {
            Ok(Ok(STREAM_TCP)) => {}
            _ => {
                let _ = send.reset(0u32.into());
                return;
            }
        }
        let port = lock(&self.state).lan_port;
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let tcp = match tokio::time::timeout(WORLD_CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(tcp)) => tcp,
            _ => {
                tracing::warn!(port, "share world: the world is not reachable on the LAN port");
                self.set_reachable(false);
                let _ = send.reset(0u32.into());
                return;
            }
        };
        self.set_reachable(true);
        game.fetch_add(1, Ordering::Relaxed);
        self.publish();
        splice(tcp, send, recv).await;
        game.fetch_sub(1, Ordering::Relaxed);
        self.publish();
    }

    fn set_reachable(&self, ok: bool) {
        let changed = {
            let mut st = lock(&self.state);
            let changed = st.world_reachable != ok;
            st.world_reachable = ok;
            changed
        };
        if changed {
            self.publish();
        }
    }

    fn sample_paths(&self) {
        let mut st = lock(&self.state);
        for p in st.peers.values_mut() {
            (p.path, p.rtt) = sample_path(&p.conn);
        }
        for p in st.pending.values_mut() {
            p.path = sample_path(&p.conn).0;
        }
    }
}

/// Answers a guest that this PC does not share a world now.
pub(crate) async fn refuse_not_hosting(conn: Connection) {
    refuse(conn, RejectReason::NotHosting).await;
}

async fn refuse(conn: Connection, reason: RejectReason) {
    if let Ok(Ok((mut send, mut recv))) = tokio::time::timeout(HELLO_TIMEOUT, conn.accept_bi()).await {
        // Read the hello so the reply is not mistaken for a reset of an unread stream.
        let _ = tokio::time::timeout(HELLO_TIMEOUT, protocol::read_hello(&mut recv)).await;
        let _ = protocol::write_reply(&mut send, Reply::Rejected(reason)).await;
        linger_close(&conn, &mut send).await;
    } else {
        conn.close(CloseCode::Rejected.code(), b"refused");
    }
}

/// Lets the guest read the final reply (it closes the connection itself), then closes.
async fn linger_close(conn: &Connection, send: &mut SendStream) {
    let _ = send.finish();
    let _ = tokio::time::timeout(LINGER, conn.closed()).await;
    conn.close(CloseCode::Rejected.code(), b"refused");
}

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Handle of a shared world. Dropping it stops sharing.
pub struct HostSession {
    shared: Arc<HostShared>,
    rx: watch::Receiver<HostSnapshot>,
    monitor: JoinHandle<()>,
}

impl std::fmt::Debug for HostSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostSession").field("node", &self.shared.node_id).finish_non_exhaustive()
    }
}

impl ShareNode {
    /// Starts sharing the world on `127.0.0.1:<lan_port>`. Fails when nothing listens on that
    /// port or a world is already being shared.
    pub async fn host(&self, opts: HostOptions) -> Result<HostSession, TunnelError> {
        if opts.lan_port == 0 {
            return Err(TunnelError::InvalidPort(0));
        }
        if self.is_hosting() {
            return Err(TunnelError::AlreadyHosting);
        }
        if !crate::lan::probe_port(opts.lan_port).await {
            return Err(TunnelError::PortUnreachable(opts.lan_port));
        }
        let node_id = self.id();
        let state = HostState {
            secret: opts.secret,
            lan_port: opts.lan_port,
            manual: opts.manual_approval,
            peers: HashMap::new(),
            pending: HashMap::new(),
            world_reachable: true,
            stopped: false,
        };
        let started_at = Instant::now();
        let initial = HostSnapshot {
            ticket: Ticket::new(node_id, state.secret.clone()).with_addrs(opts.ticket_addrs.iter().cloned()),
            lan_port: state.lan_port,
            manual_approval: state.manual,
            peers: Vec::new(),
            pending: Vec::new(),
            world_reachable: true,
            relay: self.relay_state(),
            started_at,
            stopped: false,
        };
        let (tx, rx) = watch::channel(initial);
        let shared = Arc::new(HostShared {
            node: Arc::downgrade(&self.inner),
            node_id,
            ticket_addrs: opts.ticket_addrs,
            started_at,
            state: Mutex::new(state),
            blocklist: opts.blocklist,
            tx,
        });
        {
            let mut slot = lock(&self.inner.host);
            if slot.is_some() {
                return Err(TunnelError::AlreadyHosting);
            }
            *slot = Some(shared.clone());
        }
        let weak = Arc::downgrade(&shared);
        let monitor = tokio::spawn(async move {
            loop {
                tokio::time::sleep(MONITOR_INTERVAL).await;
                let Some(s) = weak.upgrade() else { return };
                if lock(&s.state).stopped {
                    return;
                }
                s.sample_paths();
                s.publish();
            }
        });
        tracing::info!(port = shared.snapshot(&lock(&shared.state)).lan_port, "share world: hosting started");
        Ok(HostSession { shared, rx, monitor })
    }
}

impl HostSession {
    pub fn subscribe(&self) -> watch::Receiver<HostSnapshot> {
        self.rx.clone()
    }

    pub fn snapshot(&self) -> HostSnapshot {
        self.rx.borrow().clone()
    }

    pub fn ticket(&self) -> Ticket {
        self.rx.borrow().ticket.clone()
    }

    /// Replaces the invite secret: the old code stops working, connected guests stay.
    pub fn set_secret(&self, secret: InviteSecret) {
        lock(&self.shared.state).secret = secret;
        self.shared.publish();
    }

    pub fn set_manual_approval(&self, on: bool) {
        lock(&self.shared.state).manual = on;
        self.shared.publish();
    }

    /// Changes the forwarded LAN port (the world was reopened on another port).
    pub fn set_lan_port(&self, port: u16) {
        if port == 0 {
            return;
        }
        {
            let mut st = lock(&self.shared.state);
            st.lan_port = port;
            st.world_reachable = true;
        }
        self.shared.publish();
    }

    fn decide(&self, id: &PeerId, approve: bool) -> bool {
        let sender = lock(&self.shared.state).pending.get_mut(id).and_then(|p| p.decide.take());
        match sender {
            Some(tx) => tx.send(approve).is_ok(),
            None => false,
        }
    }

    pub fn approve(&self, id: &PeerId) -> bool {
        self.decide(id, true)
    }

    pub fn decline(&self, id: &PeerId) -> bool {
        self.decide(id, false)
    }

    /// Closes the guest's connection. It may come back with the code (block it to prevent that).
    pub fn kick(&self, id: &PeerId) -> bool {
        let conn = lock(&self.shared.state).peers.get(id).map(|p| p.conn.clone());
        match conn {
            Some(c) => {
                c.close(CloseCode::Kicked.code(), b"kicked");
                true
            }
            None => self.decline(id),
        }
    }

    /// Adds the peer to the blocklist (saved to disk: call from a blocking context) and closes
    /// its connection or pending request.
    pub fn block(&self, id: &PeerId) -> Result<(), TunnelError> {
        let nickname = {
            let st = lock(&self.shared.state);
            st.peers.get(id).map(|p| p.nickname.clone()).or_else(|| st.pending.get(id).map(|p| p.nickname.clone()))
        };
        lock(&self.shared.blocklist).add(BlockedPeer { id: *id, nickname, blocked_at: now_unix() })?;
        let conn = lock(&self.shared.state).peers.get(id).map(|p| p.conn.clone());
        if let Some(c) = conn {
            c.close(CloseCode::Blocked.code(), b"blocked");
        }
        self.decline(id);
        Ok(())
    }

    /// Stops sharing: every guest is disconnected.
    pub fn stop(&self) {
        self.shared.stop();
        self.monitor.abort();
    }

    pub fn is_stopped(&self) -> bool {
        lock(&self.shared.state).stopped
    }
}

impl Drop for HostSession {
    fn drop(&mut self) {
        self.stop();
    }
}
