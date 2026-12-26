//! End-to-end tunnel tests over loopback, without relays or address lookup (no internet).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes_tunnel::{
    Blocklist, GuestFailure, GuestOptions, GuestPhase, GuestSession, GuestSnapshot, HostOptions, HostSession,
    HostSnapshot, InviteSecret, NodeConfig, RelayChoice, ShareNode, Ticket, TunnelError,
};
use iroh::SecretKey;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::watch;

const WAIT: Duration = Duration::from_secs(20);

async fn node() -> ShareNode {
    ShareNode::bind(SecretKey::generate(), NodeConfig { relay: RelayChoice::Disabled, loopback_only: true })
        .await
        .unwrap()
}

/// A stand-in for the world opened to LAN: echoes every byte back.
async fn echo_world() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    port
}

async fn host(node: &ShareNode, port: u16, manual: bool) -> (HostSession, Arc<Mutex<Blocklist>>) {
    let blocklist = Arc::new(Mutex::new(Blocklist::in_memory()));
    let session = node
        .host(HostOptions {
            lan_port: port,
            secret: InviteSecret::generate(),
            manual_approval: manual,
            blocklist: blocklist.clone(),
            ticket_addrs: node.local_addrs(),
        })
        .await
        .unwrap();
    (session, blocklist)
}

async fn join(node: &ShareNode, ticket: Ticket, nick: &str) -> GuestSession {
    node.join(GuestOptions { ticket, nickname: nick.into(), local_port: Some(0) }).await.unwrap()
}

async fn wait_guest(rx: &mut watch::Receiver<GuestSnapshot>, f: impl Fn(&GuestSnapshot) -> bool) -> GuestSnapshot {
    tokio::time::timeout(WAIT, rx.wait_for(|s| f(s))).await.expect("timed out").unwrap().clone()
}

async fn wait_host(rx: &mut watch::Receiver<HostSnapshot>, f: impl Fn(&HostSnapshot) -> bool) -> HostSnapshot {
    tokio::time::timeout(WAIT, rx.wait_for(|s| f(s))).await.expect("timed out").unwrap().clone()
}

async fn echo_roundtrip(guest: &GuestSession, payload: &[u8]) {
    let mut tcp = TcpStream::connect(guest.local_addr()).await.unwrap();
    tcp.write_all(payload).await.unwrap();
    let mut back = vec![0u8; payload.len()];
    tokio::time::timeout(WAIT, tcp.read_exact(&mut back)).await.expect("timed out").unwrap();
    assert_eq!(back, payload);
}

#[tokio::test(flavor = "multi_thread")]
async fn guests_reach_the_world() {
    let port = echo_world().await;
    let (hn, gn1, gn2) = (node().await, node().await, node().await);
    let (session, _) = host(&hn, port, false).await;
    let ticket = session.ticket();
    // The ticket survives its text form.
    let ticket: Ticket = ticket.to_string().parse().unwrap();

    let g1 = join(&gn1, ticket.clone(), "Bruno_MC").await;
    let g2 = join(&gn2, ticket, "Ana_Bia").await;
    assert_eq!(g1.local_addr().ip().to_string(), "127.0.0.1");
    wait_guest(&mut g1.subscribe(), |s| s.phase == GuestPhase::Connected).await;
    wait_guest(&mut g2.subscribe(), |s| s.phase == GuestPhase::Connected).await;

    let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    tokio::join!(
        echo_roundtrip(&g1, b"hello world"),
        echo_roundtrip(&g2, &big),
        echo_roundtrip(&g1, b"second connection")
    );

    let snap = wait_host(&mut session.subscribe(), |s| s.peers.len() == 2).await;
    let mut names: Vec<_> = snap.peers.iter().map(|p| p.nickname.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Ana_Bia", "Bruno_MC"]);
    assert!(snap.peers.iter().any(|p| p.id == gn1.id()));
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_or_replaced_code_is_refused() {
    let port = echo_world().await;
    let (hn, gn) = (node().await, node().await);
    let (session, _) = host(&hn, port, false).await;
    let old = session.ticket();
    let connected = join(&gn, old.clone(), "Early").await;
    wait_guest(&mut connected.subscribe(), |s| s.phase == GuestPhase::Connected).await;

    session.set_secret(InviteSecret::generate());
    let late = join(&node().await, old, "Late").await;
    let snap = wait_guest(&mut late.subscribe(), |s| s.phase.is_finished()).await;
    assert_eq!(snap.phase, GuestPhase::Failed(GuestFailure::InvalidCode));

    // Guests already in keep playing.
    echo_roundtrip(&connected, b"still here").await;
    let fresh = join(&node().await, session.ticket(), "Fresh").await;
    wait_guest(&mut fresh.subscribe(), |s| s.phase == GuestPhase::Connected).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_approval() {
    let port = echo_world().await;
    let (hn, gn_ok, gn_no) = (node().await, node().await, node().await);
    let (session, _) = host(&hn, port, true).await;
    let mut hrx = session.subscribe();

    let ok = join(&gn_ok, session.ticket(), "Pedrinho").await;
    wait_guest(&mut ok.subscribe(), |s| s.phase == GuestPhase::AwaitingApproval).await;
    let snap = wait_host(&mut hrx, |s| s.pending.len() == 1).await;
    assert_eq!(snap.pending[0].nickname, "Pedrinho");
    assert!(session.approve(&gn_ok.id()));
    wait_guest(&mut ok.subscribe(), |s| s.phase == GuestPhase::Connected).await;
    wait_host(&mut hrx, |s| s.pending.is_empty() && s.peers.len() == 1).await;
    echo_roundtrip(&ok, b"approved").await;

    let no = join(&gn_no, session.ticket(), "Stranger").await;
    wait_host(&mut hrx, |s| s.pending.len() == 1).await;
    assert!(session.decline(&gn_no.id()));
    let snap = wait_guest(&mut no.subscribe(), |s| s.phase.is_finished()).await;
    assert_eq!(snap.phase, GuestPhase::Failed(GuestFailure::Declined));
    wait_host(&mut hrx, |s| s.pending.is_empty()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn kick_and_block() {
    let port = echo_world().await;
    let (hn, gn_k, gn_b) = (node().await, node().await, node().await);
    let (session, blocklist) = host(&hn, port, false).await;
    let mut hrx = session.subscribe();

    let k = join(&gn_k, session.ticket(), "Kicked").await;
    let b = join(&gn_b, session.ticket(), "Griefer").await;
    wait_host(&mut hrx, |s| s.peers.len() == 2).await;

    assert!(session.kick(&gn_k.id()));
    let snap = wait_guest(&mut k.subscribe(), |s| s.phase.is_finished()).await;
    assert_eq!(snap.phase, GuestPhase::Failed(GuestFailure::Kicked));

    session.block(&gn_b.id()).unwrap();
    let snap = wait_guest(&mut b.subscribe(), |s| s.phase.is_finished()).await;
    assert_eq!(snap.phase, GuestPhase::Failed(GuestFailure::Blocked));
    assert!(blocklist.lock().unwrap().contains(&gn_b.id()));
    assert_eq!(blocklist.lock().unwrap().entries()[0].nickname.as_deref(), Some("Griefer"));
    wait_host(&mut hrx, |s| s.peers.is_empty()).await;

    // A kicked guest may come back; a blocked one may not, whatever the code.
    let back = join(&gn_k, session.ticket(), "Kicked").await;
    wait_guest(&mut back.subscribe(), |s| s.phase == GuestPhase::Connected).await;
    session.set_secret(InviteSecret::generate());
    let again = join(&gn_b, session.ticket(), "Griefer2").await;
    let snap = wait_guest(&mut again.subscribe(), |s| s.phase.is_finished()).await;
    assert_eq!(snap.phase, GuestPhase::Failed(GuestFailure::Blocked));
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_guests_and_frees_the_node() {
    let port = echo_world().await;
    let (hn, gn) = (node().await, node().await);
    let (session, _) = host(&hn, port, false).await;
    let ticket = session.ticket();
    let g = join(&gn, ticket.clone(), "Bruno").await;
    wait_guest(&mut g.subscribe(), |s| s.phase == GuestPhase::Connected).await;

    session.stop();
    let snap = wait_guest(&mut g.subscribe(), |s| s.phase.is_finished()).await;
    assert_eq!(snap.phase, GuestPhase::Failed(GuestFailure::HostStopped));
    assert!(!hn.is_hosting());

    let late = join(&node().await, ticket, "Late").await;
    let snap = wait_guest(&mut late.subscribe(), |s| s.phase.is_finished()).await;
    assert_eq!(snap.phase, GuestPhase::Failed(GuestFailure::NotHosting));

    // The node can host again.
    drop(session);
    let (again, _) = host(&hn, port, false).await;
    assert!(!again.is_stopped());
}

#[tokio::test(flavor = "multi_thread")]
async fn host_start_errors() {
    let hn = node().await;
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    };
    let opts = |port| HostOptions {
        lan_port: port,
        secret: InviteSecret::generate(),
        manual_approval: false,
        blocklist: Arc::new(Mutex::new(Blocklist::in_memory())),
        ticket_addrs: vec![],
    };
    assert!(matches!(hn.host(opts(closed)).await, Err(TunnelError::PortUnreachable(p)) if p == closed));
    assert!(matches!(hn.host(opts(0)).await, Err(TunnelError::InvalidPort(0))));
    let port = echo_world().await;
    let _first = hn.host(opts(port)).await.unwrap();
    assert!(matches!(hn.host(opts(port)).await, Err(TunnelError::AlreadyHosting)));
}

#[tokio::test(flavor = "multi_thread")]
async fn world_closing_is_reported_and_port_can_change() {
    let (hn, gn) = (node().await, node().await);
    // The world is closed, but its port stays ours (bound, not listening): tests running in
    // parallel bind ephemeral ports and could otherwise take it and answer in its place.
    let (session, _closed) = loop {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (session, _) = host(&hn, port, false).await;
        drop(listener);
        let closed = TcpSocket::new_v4().unwrap();
        if closed.bind(([127, 0, 0, 1], port).into()).is_ok() {
            break (session, closed);
        }
        session.stop(); // Taken in between: start over on another port.
    };
    let g = join(&gn, session.ticket(), "Bruno").await;
    wait_guest(&mut g.subscribe(), |s| s.phase == GuestPhase::Connected).await;
    let mut tcp = TcpStream::connect(g.local_addr()).await.unwrap();
    let mut buf = [0u8; 1];
    // The host resets the stream: the game sees its connection end.
    let n = tokio::time::timeout(WAIT, tcp.read(&mut buf)).await.expect("timed out").unwrap_or(0);
    assert_eq!(n, 0);
    wait_host(&mut session.subscribe(), |s| !s.world_reachable).await;

    let new_port = echo_world().await;
    session.set_lan_port(new_port);
    assert!(session.snapshot().world_reachable);
    echo_roundtrip(&g, b"reopened").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn busy_local_port_falls_back() {
    let busy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let busy_port = busy.local_addr().unwrap().port();
    let port = echo_world().await;
    let (hn, gn) = (node().await, node().await);
    let (session, _) = host(&hn, port, false).await;
    let mut g = gn
        .join(GuestOptions { ticket: session.ticket(), nickname: "Bruno".into(), local_port: Some(busy_port) })
        .await
        .unwrap();
    let snap = g.snapshot();
    assert!(snap.port_fallback);
    assert_ne!(snap.local_addr.port(), busy_port);
    wait_guest(&mut g.subscribe(), |s| s.phase == GuestPhase::Connected).await;
    echo_roundtrip(&g, b"fallback").await;

    let addr = g.local_addr();
    g.disconnect();
    assert_eq!(g.snapshot().phase, GuestPhase::Closed);
    wait_host(&mut session.subscribe(), |s| s.peers.is_empty()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(TcpStream::connect(addr).await.is_err(), "local listener still open after disconnect");
}
