//! Live console over the Wings websocket.
//!
//! Flow: `GET /servers/{id}/websocket` → `{token, socket}`; connect to `socket` with the panel as
//! `Origin`; send `{"event":"auth","args":[token]}`; on `auth success` request the log history
//! (`send logs`) and stats (`send stats`). The node then streams `console output`, `status`,
//! `stats`, `install output`, `daemon message`/`daemon error`, backup and transfer events.
//! Before the token expires the node sends `token expiring` (and `token expired` once it did):
//! a fresh token is fetched from the panel and sent in a new `auth` event, without reconnecting.
//! A dropped socket is reconnected with exponential backoff.

use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::ORIGIN;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

use super::client::validate_command;
use super::models::{PowerSignal, PowerState, ServerId};
use super::transport::tls_config;
use super::{PanelClient, PanelError};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Debug, Clone)]
pub struct ConsoleConfig {
    /// Largest websocket message/frame accepted from the node.
    pub max_message_bytes: usize,
    pub connect_timeout: Duration,
    /// Reconnection attempts after the socket drops (0 = never reconnect).
    pub reconnect_attempts: u32,
    /// First reconnection delay (doubles each attempt, capped at 30 s).
    pub reconnect_delay: Duration,
    /// Capacity of the event channel (backpressure on the socket when the UI lags).
    pub event_buffer: usize,
    /// Ask for the recent log history after each successful authentication.
    pub request_logs: bool,
    /// Ask for a stats snapshot after each successful authentication.
    pub request_stats: bool,
}

impl Default for ConsoleConfig {
    fn default() -> Self {
        Self {
            max_message_bytes: 1024 * 1024,
            connect_timeout: Duration::from_secs(15),
            reconnect_attempts: 5,
            reconnect_delay: Duration::from_secs(1),
            event_buffer: 1024,
            request_logs: true,
            request_stats: true,
        }
    }
}

/// `stats` event payload.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConsoleStats {
    pub memory_bytes: u64,
    pub memory_limit_bytes: u64,
    /// Percent of one core.
    pub cpu_absolute: f64,
    pub network: NetworkStats,
    pub state: PowerState,
    pub disk_bytes: u64,
    /// Milliseconds.
    pub uptime: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkStats {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

/// Events delivered to the UI.
#[derive(Debug, Clone)]
pub enum ConsoleEvent {
    /// Authenticated (also after each reconnection: the UI may clear its buffer, since the log
    /// history is sent again).
    Connected,
    /// One console line (raw: may contain ANSI escapes; see [`crate::StyledText::parse`]).
    Output(String),
    InstallOutput(String),
    InstallStarted,
    InstallCompleted,
    Status(PowerState),
    Stats(ConsoleStats),
    DaemonMessage(String),
    DaemonError(String),
    BackupCompleted {
        uuid: Option<String>,
        is_successful: bool,
    },
    BackupRestoreCompleted,
    TransferLog(String),
    TransferStatus(String),
    /// The server was deleted.
    Deleted,
    /// A new token was obtained and sent (the session continues).
    TokenRefreshed,
    /// The socket dropped; reconnecting after `delay`.
    Reconnecting {
        attempt: u32,
        delay: Duration,
    },
    /// Final event. `None` when closed on request.
    Closed(Option<Arc<PanelError>>),
}

enum Outbound {
    Command(String),
    Power(PowerSignal),
    Logs,
    Stats,
    Close,
}

impl Outbound {
    fn to_message(&self) -> Message {
        let v = match self {
            Self::Command(c) => json!({ "event": "send command", "args": [c] }),
            Self::Power(p) => json!({ "event": "set state", "args": [p.as_str()] }),
            Self::Logs => json!({ "event": "send logs", "args": [null] }),
            Self::Stats => json!({ "event": "send stats", "args": [null] }),
            Self::Close => json!({}),
        };
        Message::text(v.to_string())
    }
}

/// Clonable sender for console actions. Actions sent before authentication are queued.
#[derive(Debug, Clone)]
pub struct ConsoleSender {
    tx: mpsc::Sender<Outbound>,
}

impl std::fmt::Debug for Outbound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Outbound")
    }
}

impl ConsoleSender {
    async fn push(&self, o: Outbound) -> Result<(), PanelError> {
        self.tx.send(o).await.map_err(|_| PanelError::Websocket("console closed".into()))
    }

    pub async fn send_command(&self, command: &str) -> Result<(), PanelError> {
        validate_command(command)?;
        self.push(Outbound::Command(command.to_owned())).await
    }

    pub async fn set_power(&self, signal: PowerSignal) -> Result<(), PanelError> {
        self.push(Outbound::Power(signal)).await
    }

    pub async fn request_logs(&self) -> Result<(), PanelError> {
        self.push(Outbound::Logs).await
    }

    pub async fn request_stats(&self) -> Result<(), PanelError> {
        self.push(Outbound::Stats).await
    }

    /// Closes the session; a final [`ConsoleEvent::Closed`]`(None)` follows.
    pub async fn close(&self) -> Result<(), PanelError> {
        self.push(Outbound::Close).await
    }
}

/// An open console session. The background task stops on [`ConsoleSender::close`], when the
/// socket is lost for good, or as soon as the event receiver is dropped.
#[derive(Debug)]
pub struct ConsoleHandle {
    sender: ConsoleSender,
    events: mpsc::Receiver<ConsoleEvent>,
    task: JoinHandle<()>,
}

impl ConsoleHandle {
    /// Next event; `None` after [`ConsoleEvent::Closed`].
    pub async fn next_event(&mut self) -> Option<ConsoleEvent> {
        self.events.recv().await
    }

    pub fn sender(&self) -> ConsoleSender {
        self.sender.clone()
    }

    /// Splits into the sender and the event receiver (e.g. to poll events in another task).
    pub fn into_parts(self) -> (ConsoleSender, mpsc::Receiver<ConsoleEvent>) {
        (self.sender, self.events)
    }

    /// Requests a clean close and waits (bounded) for the task to end.
    pub async fn close(mut self) {
        let _ = self.sender.close().await;
        let _ = tokio::time::timeout(Duration::from_secs(5), &mut self.task).await;
    }
}

pub(crate) async fn open(client: PanelClient, id: ServerId) -> Result<ConsoleHandle, PanelError> {
    let cfg = client.config().console.clone();
    let ws = connect(&client, &id, &cfg).await?;
    let (out_tx, out_rx) = mpsc::channel(64);
    let (ev_tx, ev_rx) = mpsc::channel(cfg.event_buffer.max(1));
    let task = tokio::spawn(run(client, id, ws, out_rx, ev_tx, cfg));
    Ok(ConsoleHandle { sender: ConsoleSender { tx: out_tx }, events: ev_rx, task })
}

fn ws_err(e: tungstenite::Error) -> PanelError {
    match e {
        tungstenite::Error::Http(resp) => match resp.status().as_u16() {
            401 | 403 => PanelError::ConsoleAuth,
            s => PanelError::Websocket(format!("handshake failed with HTTP {s}")),
        },
        other => PanelError::Websocket(other.to_string()),
    }
}

/// Fetches credentials, connects with the panel `Origin` and sends `auth`.
async fn connect(client: &PanelClient, id: &ServerId, cfg: &ConsoleConfig) -> Result<Ws, PanelError> {
    let creds = client.websocket_credentials(id).await?;
    let mut req = creds.socket.as_str().into_client_request().map_err(ws_err)?;
    let origin = HeaderValue::from_str(&client.origin()).map_err(|_| PanelError::InvalidUrl("origin"))?;
    req.headers_mut().insert(ORIGIN, origin);
    let ws_cfg = WebSocketConfig::default()
        .max_message_size(Some(cfg.max_message_bytes))
        .max_frame_size(Some(cfg.max_message_bytes));
    let connector = if creds.socket.scheme() == "wss" { Connector::Rustls(tls_config()?) } else { Connector::Plain };
    let fut = tokio_tungstenite::connect_async_tls_with_config(req, Some(ws_cfg), true, Some(connector));
    let (mut ws, _) =
        tokio::time::timeout(cfg.connect_timeout, fut).await.map_err(|_| PanelError::Timeout)?.map_err(ws_err)?;
    ws.send(auth_message(&creds.token)).await.map_err(ws_err)?;
    Ok(ws)
}

fn auth_message(token: &hermes_core::SecretString) -> Message {
    Message::text(json!({ "event": "auth", "args": [token.expose()] }).to_string())
}

enum SessionEnd {
    /// Closed on request (or every sender is gone).
    Requested,
    /// The event receiver was dropped: nobody listens.
    Abandoned,
    /// Will not get better by reconnecting.
    Fatal(PanelError),
    /// Socket lost: reconnect.
    Lost(PanelError),
}

fn is_fatal(e: &PanelError) -> bool {
    matches!(e, PanelError::Unauthorized | PanelError::Forbidden | PanelError::NotFound | PanelError::ConsoleAuth)
}

async fn run(
    client: PanelClient,
    id: ServerId,
    mut ws: Ws,
    mut out_rx: mpsc::Receiver<Outbound>,
    ev_tx: mpsc::Sender<ConsoleEvent>,
    cfg: ConsoleConfig,
) {
    let mut attempt = 0u32;
    loop {
        let end = session(&client, &id, &mut ws, &mut out_rx, &ev_tx, &cfg, &mut attempt).await;
        let mut error = match end {
            SessionEnd::Requested => {
                let _ = ev_tx.send(ConsoleEvent::Closed(None)).await;
                return;
            }
            SessionEnd::Abandoned => return,
            SessionEnd::Fatal(e) => {
                let _ = ev_tx.send(ConsoleEvent::Closed(Some(Arc::new(e)))).await;
                return;
            }
            SessionEnd::Lost(e) => e,
        };
        loop {
            attempt += 1;
            if attempt > cfg.reconnect_attempts {
                let _ = ev_tx.send(ConsoleEvent::Closed(Some(Arc::new(error)))).await;
                return;
            }
            let factor = 2u32.saturating_pow(attempt - 1);
            let delay = cfg.reconnect_delay.saturating_mul(factor).min(Duration::from_secs(30));
            tracing::debug!(attempt, ?delay, err = %error, "console socket lost; reconnecting");
            if ev_tx.send(ConsoleEvent::Reconnecting { attempt, delay }).await.is_err() {
                return;
            }
            tokio::time::sleep(delay).await;
            match connect(&client, &id, &cfg).await {
                Ok(new_ws) => {
                    ws = new_ws;
                    break;
                }
                Err(e) if is_fatal(&e) => {
                    let _ = ev_tx.send(ConsoleEvent::Closed(Some(Arc::new(e)))).await;
                    return;
                }
                Err(e) => error = e,
            }
        }
    }
}

#[derive(Deserialize)]
struct Incoming {
    event: String,
    #[serde(default)]
    args: Option<Vec<serde_json::Value>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct BackupEvent {
    uuid: Option<String>,
    is_successful: bool,
}

async fn session(
    client: &PanelClient,
    id: &ServerId,
    ws: &mut Ws,
    out_rx: &mut mpsc::Receiver<Outbound>,
    ev_tx: &mpsc::Sender<ConsoleEvent>,
    cfg: &ConsoleConfig,
    attempt: &mut u32,
) -> SessionEnd {
    let mut authed = false;
    // `jwt error` right after a refresh means the panel keeps handing out bad tokens.
    let mut jwt_errors = 0u32;
    macro_rules! emit {
        ($ev:expr) => {
            if ev_tx.send($ev).await.is_err() {
                return SessionEnd::Abandoned;
            }
        };
    }
    macro_rules! send {
        ($msg:expr) => {
            if let Err(e) = ws.send($msg).await {
                return SessionEnd::Lost(ws_err(e));
            }
        };
    }
    loop {
        tokio::select! {
            msg = ws.next() => {
                let text = match msg {
                    None => return SessionEnd::Lost(PanelError::Websocket("connection closed".into())),
                    Some(Err(e)) => return SessionEnd::Lost(ws_err(e)),
                    Some(Ok(Message::Close(_))) => return SessionEnd::Lost(PanelError::Websocket("closed by the node".into())),
                    Some(Ok(Message::Text(t))) => t,
                    Some(Ok(_)) => continue,
                };
                let Ok(incoming) = serde_json::from_str::<Incoming>(text.as_str()) else {
                    tracing::trace!("ignoring malformed console message");
                    continue;
                };
                let args = incoming.args.unwrap_or_default();
                let strings = || args.iter().filter_map(|v| v.as_str()).map(str::to_owned).collect::<Vec<_>>();
                let first = || args.first().and_then(|v| v.as_str()).unwrap_or_default().to_owned();
                match incoming.event.as_str() {
                    "auth success" => {
                        jwt_errors = 0;
                        if authed {
                            // Re-authentication after a token refresh: same session.
                            continue;
                        }
                        authed = true;
                        *attempt = 0;
                        emit!(ConsoleEvent::Connected);
                        if cfg.request_logs {
                            send!(Outbound::Logs.to_message());
                        }
                        if cfg.request_stats {
                            send!(Outbound::Stats.to_message());
                        }
                    }
                    "token expiring" | "token expired" | "jwt error" => {
                        if incoming.event == "jwt error" {
                            jwt_errors += 1;
                            if jwt_errors > 1 {
                                return SessionEnd::Fatal(PanelError::ConsoleAuth);
                            }
                        }
                        match client.websocket_credentials(id).await {
                            Ok(creds) => {
                                send!(auth_message(&creds.token));
                                emit!(ConsoleEvent::TokenRefreshed);
                            }
                            Err(e) if is_fatal(&e) => return SessionEnd::Fatal(e),
                            Err(e) => return SessionEnd::Lost(e),
                        }
                    }
                    "console output" => {
                        for line in strings() {
                            emit!(ConsoleEvent::Output(trim_line(line)));
                        }
                    }
                    "install output" => {
                        for line in strings() {
                            emit!(ConsoleEvent::InstallOutput(trim_line(line)));
                        }
                    }
                    "install started" => emit!(ConsoleEvent::InstallStarted),
                    "install completed" => emit!(ConsoleEvent::InstallCompleted),
                    "status" => emit!(ConsoleEvent::Status(PowerState::parse(&first()))),
                    "stats" => match serde_json::from_str::<ConsoleStats>(&first()) {
                        Ok(s) => emit!(ConsoleEvent::Stats(s)),
                        Err(_) => tracing::trace!("ignoring malformed stats"),
                    },
                    "daemon message" => emit!(ConsoleEvent::DaemonMessage(trim_line(first()))),
                    "daemon error" => emit!(ConsoleEvent::DaemonError(trim_line(first()))),
                    "backup completed" => {
                        let b: BackupEvent = serde_json::from_str(&first()).unwrap_or_default();
                        emit!(ConsoleEvent::BackupCompleted { uuid: b.uuid, is_successful: b.is_successful });
                    }
                    "backup restore completed" => emit!(ConsoleEvent::BackupRestoreCompleted),
                    "transfer logs" => emit!(ConsoleEvent::TransferLog(trim_line(first()))),
                    "transfer status" => emit!(ConsoleEvent::TransferStatus(first())),
                    "deleted" => emit!(ConsoleEvent::Deleted),
                    _ => {}
                }
            }
            () = ev_tx.closed() => {
                let _ = ws.close(None).await;
                return SessionEnd::Abandoned;
            }
            out = out_rx.recv(), if authed => match out {
                None => {
                    let _ = ws.close(None).await;
                    return SessionEnd::Requested;
                }
                Some(Outbound::Close) => {
                    let _ = ws.close(None).await;
                    return SessionEnd::Requested;
                }
                Some(o) => send!(o.to_message()),
            },
        }
    }
}

fn trim_line(mut s: String) -> String {
    while s.ends_with(['\n', '\r']) {
        s.pop();
    }
    s
}
