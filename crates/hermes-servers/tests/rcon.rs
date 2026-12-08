//! RCON client against an in-process fake server that mimics vanilla Minecraft: one `read()`
//! per request (two coalesced requests make it drop the connection), 4096-byte fragments,
//! "Unknown request" replies to type-0 packets and id `-1` on a wrong password.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use hermes_core::{Localize, SecretString};
use hermes_servers::rcon::{FragmentStrategy, RconOperation};
use hermes_servers::{NetworkScope, RconClient, RconConfig, RconError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const PASSWORD: &str = "s3cret";

fn packet(id: i32, kind: i32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&((body.len() + 10) as i32).to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(body);
    out.extend_from_slice(&[0, 0]);
    out
}

struct FakeServer {
    addr: SocketAddr,
    connections: Arc<AtomicUsize>,
}

async fn start() -> FakeServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let connections = Arc::new(AtomicUsize::new(0));
    let count = connections.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(serve(sock));
        }
    });
    FakeServer { addr, connections }
}

async fn serve(mut sock: TcpStream) {
    let mut authed = false;
    let mut buf = [0u8; 1460];
    loop {
        // Vanilla: a single read, which must contain exactly one packet.
        let Ok(n) = sock.read(&mut buf).await else { return };
        if n < 14 {
            return;
        }
        let len = i32::from_le_bytes(buf[0..4].try_into().unwrap()) as usize;
        if len != n - 4 {
            return; // coalesced or partial request: vanilla closes the connection
        }
        let id = i32::from_le_bytes(buf[4..8].try_into().unwrap());
        let kind = i32::from_le_bytes(buf[8..12].try_into().unwrap());
        let body = String::from_utf8_lossy(&buf[12..n - 2]).into_owned();
        let reply: Vec<u8> = match kind {
            3 if body == PASSWORD => {
                authed = true;
                packet(id, 2, b"")
            }
            3 => packet(-1, 2, b""),
            2 if !authed => packet(-1, 2, b""),
            2 => match body.as_str() {
                "list" => packet(id, 0, "§6There are §c0§6 of a max of §c20§6 players online: ".as_bytes()),
                "big" => {
                    let mut out = packet(id, 0, &[b'a'; 4096]);
                    out.extend(packet(id, 0, &[b'b'; 4096]));
                    out.extend(packet(id, 0, &[b'c'; 100]));
                    out
                }
                "hang" => continue,
                "drop" => return,
                other => packet(id, 0, format!("Unknown command: {other}").as_bytes()),
            },
            other => packet(id, 0, format!("Unknown request {other:x}").as_bytes()),
        };
        // Write fragments separately, like the server does.
        for chunk in reply.chunks(4096 + 14) {
            if sock.write_all(chunk).await.is_err() {
                return;
            }
        }
    }
}

fn cfg(addr: SocketAddr) -> RconConfig {
    let mut c = RconConfig::new(addr.ip().to_string(), addr.port());
    c.request_timeout = Duration::from_millis(500);
    c
}

#[tokio::test]
async fn login_and_command_with_formatting() {
    let server = start().await;
    let mut client = RconClient::connect(cfg(server.addr), SecretString::new(PASSWORD)).await.unwrap();
    assert!(client.is_connected());
    assert_eq!(client.network_scope(), NetworkScope::Loopback);
    assert!(!client.network_scope().plaintext_warning());

    let resp = client.execute("/list").await.unwrap();
    assert_eq!(resp.fragments, 1);
    assert_eq!(resp.plain(), "There are 0 of a max of 20 players online: ");
    let styled = resp.styled();
    assert_eq!(styled.spans.len(), 5);
    assert_eq!(styled.spans[1].text, "0");

    // Several commands on the same connection (stale sentinel replies are skipped).
    for _ in 0..3 {
        assert!(client.execute("foo").await.unwrap().body.starts_with("Unknown command"));
    }
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn wrong_password() {
    let server = start().await;
    let err = RconClient::connect(cfg(server.addr), SecretString::new("nope")).await.unwrap_err();
    assert!(matches!(err, RconError::AuthFailed), "{err:?}");
    assert_eq!(err.message().id, "servers-rcon-auth-failed");
    assert!(!format!("{err:?} {err}").contains("nope"));
}

#[tokio::test]
async fn fragmented_response_is_reassembled() {
    let server = start().await;
    let mut client = RconClient::connect(cfg(server.addr), SecretString::new(PASSWORD)).await.unwrap();
    let resp = client.execute("big").await.unwrap();
    assert_eq!(resp.fragments, 3);
    assert_eq!(resp.body.len(), 4096 * 2 + 100);
    assert!(resp.body.starts_with('a') && resp.body.ends_with('c'));
    // The connection survived the sentinel exchange.
    assert!(client.execute("list").await.is_ok());
    assert_eq!(server.connections.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn short_packet_strategy() {
    let server = start().await;
    let mut c = cfg(server.addr);
    c.fragments = FragmentStrategy::ShortPacket;
    let mut client = RconClient::connect(c, SecretString::new(PASSWORD)).await.unwrap();
    assert_eq!(client.execute("big").await.unwrap().fragments, 3);
    assert_eq!(client.execute("list").await.unwrap().fragments, 1);
}

#[tokio::test]
async fn timeout_then_automatic_reconnect() {
    let server = start().await;
    let mut client = RconClient::connect(cfg(server.addr), SecretString::new(PASSWORD)).await.unwrap();
    let err = client.execute("hang").await.unwrap_err();
    assert!(matches!(err, RconError::Timeout(RconOperation::Command)), "{err:?}");
    assert_eq!(err.message().id, "servers-rcon-timeout");
    assert!(!client.is_connected(), "a timed-out connection is never reused");

    assert!(client.execute("list").await.is_ok());
    assert_eq!(server.connections.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn server_closing_the_connection() {
    let server = start().await;
    let mut client = RconClient::connect(cfg(server.addr), SecretString::new(PASSWORD)).await.unwrap();
    let err = client.execute("drop").await.unwrap_err();
    assert!(err.is_connection_error(), "{err:?}");
    assert!(client.execute("list").await.is_ok());

    let mut no_auto = cfg(server.addr);
    no_auto.auto_reconnect = false;
    let mut client = RconClient::connect(no_auto, SecretString::new(PASSWORD)).await.unwrap();
    client.disconnect().await;
    assert!(matches!(client.execute("list").await, Err(RconError::Disconnected)));
    client.reconnect().await.unwrap();
    assert!(client.execute("list").await.is_ok());
}

#[tokio::test]
async fn connection_refused_and_invalid_input() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let mut c = cfg(addr);
    c.connect_timeout = Duration::from_secs(10);
    let err = RconClient::connect(c, SecretString::new(PASSWORD)).await.unwrap_err();
    assert!(matches!(err, RconError::ConnectionRefused { .. }), "{err:?}");
    assert_eq!(err.message().id, "servers-rcon-connection-refused");

    let err = RconClient::connect(RconConfig::new("bad host", 25575), SecretString::new("x")).await.unwrap_err();
    assert!(matches!(err, RconError::InvalidAddress { .. }));

    let server = start().await;
    let mut client = RconClient::connect(cfg(server.addr), SecretString::new(PASSWORD)).await.unwrap();
    let long = "say ".to_owned() + &"x".repeat(2000);
    assert!(matches!(client.execute(&long).await, Err(RconError::CommandTooLong { max: 1446, .. })));
    assert!(matches!(client.execute("  ").await, Err(RconError::InvalidCommand(_))));
    assert!(matches!(client.execute("a\0b").await, Err(RconError::InvalidCommand(_))));
    assert!(client.is_connected());
}
