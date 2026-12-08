//! Console websocket against a fake Wings node (tokio-tungstenite server) and wiremock for the
//! panel's `/websocket` credentials endpoint.

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use hermes_core::SecretString;
use hermes_net::{HttpClient, HttpClientConfig};
use hermes_servers::panel::{ConsoleConfig, ConsoleEvent, ConsoleHandle, PowerSignal, PowerState, ServerId};
use hermes_servers::{PanelClient, PanelConfig, PanelError};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

type Ws = WebSocketStream<TcpStream>;

async fn accept(listener: &TcpListener, expected_origin: &str) -> Ws {
    let (sock, _) = listener.accept().await.unwrap();
    let expected = expected_origin.to_owned();
    tokio_tungstenite::accept_hdr_async(sock, move |req: &Request, resp: Response| {
        let origin = req.headers().get("origin").and_then(|v| v.to_str().ok()).unwrap_or_default();
        assert_eq!(origin, expected, "Wings checks the Origin header");
        Ok(resp)
    })
    .await
    .unwrap()
}

async fn recv(ws: &mut Ws) -> (String, Vec<Value>) {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap();
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(t.as_str()).unwrap();
            let event = v["event"].as_str().unwrap().to_owned();
            let args = v["args"].as_array().cloned().unwrap_or_default();
            return (event, args);
        }
    }
}

async fn send(ws: &mut Ws, event: &str, args: Value) {
    ws.send(Message::text(json!({ "event": event, "args": args }).to_string())).await.unwrap();
}

async fn next(h: &mut ConsoleHandle) -> ConsoleEvent {
    tokio::time::timeout(Duration::from_secs(5), h.next_event()).await.expect("event timeout").expect("channel open")
}

async fn credentials_mock(panel: &MockServer, token: &str, socket: &str, times: Option<u64>) {
    let mut m = Mock::given(method("GET")).and(path("/api/client/servers/1a7ce997/websocket")).respond_with(
        ResponseTemplate::new(200).set_body_json(json!({ "data": { "token": token, "socket": socket } })),
    );
    if let Some(n) = times {
        m = m.up_to_n_times(n).with_priority(1);
    }
    m.mount(panel).await;
}

fn client(panel: &MockServer) -> PanelClient {
    let cfg = PanelConfig {
        allow_insecure_localhost: true,
        console: ConsoleConfig { reconnect_delay: Duration::from_millis(10), ..ConsoleConfig::default() },
        ..PanelConfig::default()
    };
    let http = HttpClient::new(HttpClientConfig::default()).unwrap();
    PanelClient::new(http, &panel.uri(), SecretString::new("ptlc_console"), cfg).unwrap()
}

#[tokio::test]
async fn console_auth_logs_stats_commands_token_refresh_and_reconnect() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socket = format!("ws://{}/api/servers/uuid/ws", listener.local_addr().unwrap());
    let panel = MockServer::start().await;
    let origin = panel.uri();
    credentials_mock(&panel, "token-1", &socket, Some(1)).await;
    credentials_mock(&panel, "token-2", &socket, None).await;

    let node = tokio::spawn(async move {
        // --- first connection
        let mut ws = accept(&listener, &origin).await;
        assert_eq!(recv(&mut ws).await, ("auth".to_owned(), vec![json!("token-1")]));
        send(&mut ws, "auth success", json!([])).await;
        send(&mut ws, "status", json!(["running"])).await;
        let mut requested = vec![recv(&mut ws).await.0, recv(&mut ws).await.0];
        requested.sort();
        assert_eq!(requested, ["send logs", "send stats"]);
        send(&mut ws, "console output", json!(["\u{1b}[33m[Server] Done (3.1s)!\r\n", "second line"])).await;
        let stats = json!({
            "memory_bytes": 1024, "memory_limit_bytes": 4096, "cpu_absolute": 50.5,
            "network": { "rx_bytes": 1, "tx_bytes": 2 }, "state": "running", "disk_bytes": 99, "uptime": 1000
        });
        send(&mut ws, "stats", json!([stats.to_string()])).await;

        // --- token refresh on the same socket
        send(&mut ws, "token expiring", json!([])).await;
        assert_eq!(recv(&mut ws).await, ("auth".to_owned(), vec![json!("token-2")]));
        send(&mut ws, "auth success", json!([])).await;

        // --- commands from the UI (no duplicate "send logs" after the re-auth)
        assert_eq!(recv(&mut ws).await, ("send command".to_owned(), vec![json!("say hi")]));
        assert_eq!(recv(&mut ws).await, ("set state".to_owned(), vec![json!("restart")]));
        send(&mut ws, "daemon message", json!(["Updating process configuration files..."])).await;

        // --- the node drops the socket: the client reconnects with fresh credentials
        drop(ws);
        let mut ws = accept(&listener, &origin).await;
        assert_eq!(recv(&mut ws).await, ("auth".to_owned(), vec![json!("token-2")]));
        send(&mut ws, "auth success", json!([])).await;
        let _ = recv(&mut ws).await; // send logs
        let _ = recv(&mut ws).await; // send stats
        send(&mut ws, "console output", json!(["after reconnect"])).await;
        // The client closes cleanly.
        while let Some(Ok(m)) = ws.next().await {
            if m.is_close() {
                break;
            }
        }
    });

    let c = client(&panel);
    let mut h = c.open_console(&ServerId::new("1a7ce997").unwrap()).await.unwrap();
    let sender = h.sender();
    // Queued until authenticated.
    assert!(matches!(next(&mut h).await, ConsoleEvent::Connected));
    assert!(matches!(next(&mut h).await, ConsoleEvent::Status(PowerState::Running)));
    match next(&mut h).await {
        ConsoleEvent::Output(line) => {
            assert_eq!(line, "\u{1b}[33m[Server] Done (3.1s)!");
            assert_eq!(hermes_servers::strip_formatting(&line), "[Server] Done (3.1s)!");
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(next(&mut h).await, ConsoleEvent::Output(l) if l == "second line"));
    match next(&mut h).await {
        ConsoleEvent::Stats(s) => {
            assert_eq!(s.memory_limit_bytes, 4096);
            assert_eq!(s.network.tx_bytes, 2);
            assert_eq!(s.state, PowerState::Running);
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(next(&mut h).await, ConsoleEvent::TokenRefreshed));

    sender.send_command("say hi").await.unwrap();
    sender.set_power(PowerSignal::Restart).await.unwrap();
    assert!(matches!(sender.send_command("two\nlines").await, Err(PanelError::InvalidCommand)));
    assert!(matches!(next(&mut h).await, ConsoleEvent::DaemonMessage(m) if m.starts_with("Updating")));

    assert!(matches!(next(&mut h).await, ConsoleEvent::Reconnecting { attempt: 1, .. }));
    assert!(matches!(next(&mut h).await, ConsoleEvent::Connected));
    assert!(matches!(next(&mut h).await, ConsoleEvent::Output(l) if l == "after reconnect"));

    sender.close().await.unwrap();
    assert!(matches!(next(&mut h).await, ConsoleEvent::Closed(None)));
    node.await.unwrap();
}

#[tokio::test]
async fn rejected_token_closes_the_console() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socket = format!("ws://{}/ws", listener.local_addr().unwrap());
    let panel = MockServer::start().await;
    let origin = panel.uri();
    credentials_mock(&panel, "bad-token", &socket, None).await;

    let node = tokio::spawn(async move {
        let mut ws = accept(&listener, &origin).await;
        let _ = recv(&mut ws).await;
        send(&mut ws, "jwt error", json!(["jwt: exp claim is invalid"])).await;
        // The client fetches a new token once...
        assert_eq!(recv(&mut ws).await.0, "auth");
        // ...and gives up when that one is rejected too.
        send(&mut ws, "jwt error", json!(["jwt: exp claim is invalid"])).await;
        let _ = ws.next().await;
    });

    let c = client(&panel);
    let mut h = c.open_console(&ServerId::new("1a7ce997").unwrap()).await.unwrap();
    assert!(matches!(next(&mut h).await, ConsoleEvent::TokenRefreshed));
    match next(&mut h).await {
        ConsoleEvent::Closed(Some(e)) => assert!(matches!(*e, PanelError::ConsoleAuth), "{e:?}"),
        other => panic!("{other:?}"),
    }
    node.await.unwrap();
}

#[tokio::test]
async fn credentials_errors_and_insecure_sockets() {
    let panel = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/client/servers/1a7ce997/websocket"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&panel)
        .await;
    let c = client(&panel);
    let err = c.open_console(&ServerId::new("1a7ce997").unwrap()).await.unwrap_err();
    assert!(matches!(err, PanelError::Forbidden), "{err:?}");

    let panel = MockServer::start().await;
    credentials_mock(&panel, "t", "ws://node.example.com:8080/api/servers/x/ws", None).await;
    let err = client(&panel).open_console(&ServerId::new("1a7ce997").unwrap()).await.unwrap_err();
    assert!(matches!(err, PanelError::InsecureTransport { .. }), "{err:?}");
}
