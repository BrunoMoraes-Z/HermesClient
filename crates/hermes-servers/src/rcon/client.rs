use std::net::SocketAddr;
use std::time::Duration;

use hermes_core::SecretString;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use super::packet::{self, Packet, TYPE_AUTH, TYPE_AUTH_RESPONSE, TYPE_COMMAND, TYPE_RESPONSE};
use super::{RconError, RconOperation};
use crate::scope::NetworkScope;
use crate::text::StyledText;

/// Default Minecraft RCON port (`rcon.port` in `server.properties`).
pub const DEFAULT_PORT: u16 = 25575;

/// Payload size at which Minecraft splits a response into several packets.
const MINECRAFT_FRAGMENT: usize = 4096;

/// How the end of a (possibly fragmented) response is detected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FragmentStrategy {
    /// After the first response packet, send an empty type-`0` packet with a new id and read
    /// until its reply arrives. Exact; works with vanilla, Paper, Spigot, Fabric and Source.
    #[default]
    Sentinel,
    /// Stop at the first packet shorter than 4096 bytes. For servers that drop the connection
    /// on unknown packet types. A response of exactly 4096 bytes waits for the timeout.
    ShortPacket,
}

#[derive(Debug, Clone)]
pub struct RconConfig {
    pub host: String,
    pub port: u16,
    pub connect_timeout: Duration,
    /// Timeout for the login and for each command (whole response).
    pub request_timeout: Duration,
    /// Largest command body. Minecraft drops the connection above 1446 bytes.
    pub max_command_bytes: usize,
    /// Largest accepted packet (length field). Minecraft sends at most 4096 + 10.
    pub max_packet_bytes: usize,
    /// Largest accepted response (all fragments together).
    pub max_response_bytes: usize,
    pub fragments: FragmentStrategy,
    /// Reconnect (and log in again) transparently when the connection was lost.
    pub auto_reconnect: bool,
}

impl RconConfig {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            connect_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(10),
            max_command_bytes: 1446,
            max_packet_bytes: 16 * 1024,
            max_response_bytes: 1024 * 1024,
            fragments: FragmentStrategy::default(),
            auto_reconnect: true,
        }
    }

    /// Scope of the configured host before connecting (see [`RconClient::network_scope`]).
    pub fn network_scope(&self) -> NetworkScope {
        NetworkScope::of_host(&self.host)
    }
}

/// Response to a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RconResponse {
    /// Raw body (may contain `§` formatting codes).
    pub body: String,
    /// Number of packets the response arrived in.
    pub fragments: usize,
}

impl RconResponse {
    /// Body split into styled spans for display.
    pub fn styled(&self) -> StyledText {
        StyledText::parse(&self.body)
    }

    /// Body without formatting codes.
    pub fn plain(&self) -> String {
        crate::text::strip_formatting(&self.body)
    }
}

struct Conn {
    stream: BufReader<TcpStream>,
}

/// An authenticated RCON connection.
///
/// Methods take `&mut self`: one command at a time (the protocol has no multiplexing worth
/// relying on). Share it behind a `tokio::sync::Mutex` if needed.
///
/// Reconnection: after a timeout or a broken response the connection is dropped (its state is
/// unknown) and the error returned; the next [`RconClient::execute`] reconnects when
/// [`RconConfig::auto_reconnect`] is on. A command is resent automatically only when writing it
/// failed, never after it may have reached the server.
pub struct RconClient {
    cfg: RconConfig,
    password: SecretString,
    conn: Option<Conn>,
    peer: Option<SocketAddr>,
    next_id: i32,
}

impl std::fmt::Debug for RconClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RconClient")
            .field("host", &self.cfg.host)
            .field("port", &self.cfg.port)
            .field("connected", &self.conn.is_some())
            .finish_non_exhaustive()
    }
}

impl RconClient {
    /// Connects and logs in.
    pub async fn connect(cfg: RconConfig, password: SecretString) -> Result<Self, RconError> {
        let mut client = Self { cfg, password, conn: None, peer: None, next_id: 0 };
        client.reconnect().await?;
        Ok(client)
    }

    pub fn config(&self) -> &RconConfig {
        &self.cfg
    }

    pub fn is_connected(&self) -> bool {
        self.conn.is_some()
    }

    /// Scope of the address actually connected to (falls back to the configured host).
    pub fn network_scope(&self) -> NetworkScope {
        self.peer.map_or_else(|| self.cfg.network_scope(), |p| NetworkScope::of_ip(p.ip()))
    }

    /// Drops the current connection (if any), connects and logs in again.
    pub async fn reconnect(&mut self) -> Result<(), RconError> {
        self.conn = None;
        let host = self.cfg.host.trim().to_owned();
        let port = self.cfg.port;
        if host.is_empty() || port == 0 || host.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/') {
            return Err(RconError::InvalidAddress { host, port });
        }
        let pw = self.password.expose().as_bytes();
        if pw.is_empty() || pw.len() > self.cfg.max_command_bytes || pw.contains(&0) {
            // The server could never accept it (and the password never goes into an error).
            return Err(RconError::AuthFailed);
        }
        let target = host.trim_start_matches('[').trim_end_matches(']').to_owned();
        let stream =
            match tokio::time::timeout(self.cfg.connect_timeout, TcpStream::connect((target.as_str(), port))).await {
                Err(_) => return Err(RconError::Timeout(RconOperation::Connect)),
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                    return Err(RconError::ConnectionRefused { host, port });
                }
                Ok(Err(source)) => return Err(RconError::Unreachable { host, port, source }),
                Ok(Ok(s)) => s,
            };
        // Small packets, one at a time: avoid Nagle delays.
        stream.set_nodelay(true)?;
        self.peer = stream.peer_addr().ok();
        let mut conn = Conn { stream: BufReader::new(stream) };
        let id = self.take_id();
        let max_packet = self.cfg.max_packet_bytes;
        let password = self.password.expose().as_bytes();
        let login = async {
            conn.stream.get_mut().write_all(&packet::encode(id, TYPE_AUTH, password)).await?;
            loop {
                let p = packet::read_packet(&mut conn.stream, max_packet).await?;
                match p.kind {
                    TYPE_AUTH_RESPONSE if p.id == -1 => return Err(RconError::AuthFailed),
                    TYPE_AUTH_RESPONSE if p.id == id => return Ok(()),
                    // Source servers send an empty RESPONSE_VALUE before the auth response.
                    TYPE_RESPONSE => continue,
                    _ => return Err(RconError::Protocol(format!("unexpected login reply (type {})", p.kind))),
                }
            }
        };
        match tokio::time::timeout(self.cfg.request_timeout, login).await {
            Err(_) => return Err(RconError::Timeout(RconOperation::Login)),
            // A server that closes the socket on a bad password.
            Ok(Err(RconError::Disconnected)) => return Err(RconError::AuthFailed),
            Ok(Err(e)) => return Err(e),
            Ok(Ok(())) => {}
        }
        tracing::debug!(host = %self.cfg.host, port, "RCON connected");
        self.conn = Some(conn);
        Ok(())
    }

    /// Closes the connection. The client can still be used: the next command reconnects
    /// (when [`RconConfig::auto_reconnect`] is on).
    pub async fn disconnect(&mut self) {
        if let Some(mut c) = self.conn.take() {
            let _ = c.stream.get_mut().shutdown().await;
        }
    }

    fn take_id(&mut self) -> i32 {
        // Positive ids only: -1 means "auth failed".
        self.next_id = if self.next_id >= i32::MAX - 1 { 1 } else { self.next_id + 1 };
        self.next_id
    }

    /// Runs a command (without the leading `/`) and returns the whole response.
    pub async fn execute(&mut self, command: &str) -> Result<RconResponse, RconError> {
        let command = command.strip_prefix('/').unwrap_or(command);
        if command.trim().is_empty() {
            return Err(RconError::InvalidCommand("empty command"));
        }
        if command.contains('\0') {
            return Err(RconError::InvalidCommand("NUL character"));
        }
        if command.len() > self.cfg.max_command_bytes {
            return Err(RconError::CommandTooLong { len: command.len(), max: self.cfg.max_command_bytes });
        }
        if self.conn.is_none() {
            if !self.cfg.auto_reconnect {
                return Err(RconError::Disconnected);
            }
            self.reconnect().await?;
        }

        let id = self.take_id();
        let request = packet::encode(id, TYPE_COMMAND, command.as_bytes());
        let mut retried = false;
        loop {
            let Some(conn) = self.conn.as_mut() else { return Err(RconError::Disconnected) };
            match conn.stream.get_mut().write_all(&request).await {
                Ok(()) => break,
                Err(e) if self.cfg.auto_reconnect && !retried && is_dead_connection(&e) => {
                    // The command never left: safe to reconnect and resend once.
                    tracing::debug!("RCON connection lost before sending; reconnecting");
                    retried = true;
                    self.reconnect().await?;
                }
                Err(e) => {
                    self.conn = None;
                    return Err(e.into());
                }
            }
        }

        let sentinel_id = self.take_id();
        let timeout = self.cfg.request_timeout;
        let result = tokio::time::timeout(timeout, self.read_response(id, sentinel_id)).await;
        match result {
            Ok(Ok(resp)) => Ok(resp),
            Ok(Err(e)) => {
                if e.is_connection_error() || matches!(e, RconError::ResponseTooLarge { .. }) {
                    self.conn = None;
                }
                Err(e)
            }
            Err(_) => {
                // Unknown stream state: never reuse it.
                self.conn = None;
                Err(RconError::Timeout(RconOperation::Command))
            }
        }
    }

    async fn read_response(&mut self, id: i32, sentinel_id: i32) -> Result<RconResponse, RconError> {
        let max_packet = self.cfg.max_packet_bytes;
        let max_response = self.cfg.max_response_bytes;
        let strategy = self.cfg.fragments;
        let conn = self.conn.as_mut().ok_or(RconError::Disconnected)?;
        let mut body: Vec<u8> = Vec::new();
        let mut fragments = 0usize;
        let mut sentinel_sent = false;
        loop {
            let Packet { id: pid, kind, body: chunk } = packet::read_packet(&mut conn.stream, max_packet).await?;
            if pid == id && kind == TYPE_RESPONSE {
                fragments += 1;
                if body.len() + chunk.len() > max_response {
                    return Err(RconError::ResponseTooLarge { limit: max_response });
                }
                let last_short = chunk.len() < MINECRAFT_FRAGMENT;
                body.extend_from_slice(&chunk);
                match strategy {
                    FragmentStrategy::ShortPacket if last_short => break,
                    FragmentStrategy::ShortPacket => {}
                    FragmentStrategy::Sentinel if !sentinel_sent => {
                        // Sent only now: the server has consumed the command packet, so the two
                        // requests cannot be coalesced into one read on its side.
                        conn.stream.get_mut().write_all(&packet::encode(sentinel_id, TYPE_RESPONSE, b"")).await?;
                        sentinel_sent = true;
                    }
                    FragmentStrategy::Sentinel => {}
                }
            } else if pid == sentinel_id && sentinel_sent {
                break;
            } else if pid == -1 {
                return Err(RconError::AuthFailed);
            } else {
                // Leftover reply from an earlier request (e.g. the second Source sentinel echo).
                tracing::trace!(pid, kind, "skipping stale RCON packet");
            }
        }
        Ok(RconResponse { body: String::from_utf8_lossy(&body).into_owned(), fragments })
    }
}

fn is_dead_connection(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    matches!(e.kind(), BrokenPipe | ConnectionReset | ConnectionAborted | NotConnected)
}
