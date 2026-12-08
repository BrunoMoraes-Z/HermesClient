use hermes_core::{Localize, Message};

/// What was in progress when an [`RconError::Timeout`] happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RconOperation {
    Connect,
    Login,
    Command,
}

impl RconOperation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Login => "login",
            Self::Command => "command",
        }
    }
}

impl std::fmt::Display for RconOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RconError {
    #[error("invalid RCON address {host}:{port}")]
    InvalidAddress { host: String, port: u16 },
    #[error("connection to {host}:{port} was refused (is RCON enabled and the port correct?)")]
    ConnectionRefused { host: String, port: u16 },
    #[error("could not reach {host}:{port}: {source}")]
    Unreachable {
        host: String,
        port: u16,
        #[source]
        source: std::io::Error,
    },
    #[error("RCON {0} timed out")]
    Timeout(RconOperation),
    #[error("RCON authentication failed (wrong password)")]
    AuthFailed,
    #[error("command is {len} bytes long; the server accepts at most {max}")]
    CommandTooLong { len: usize, max: usize },
    #[error("invalid command: {0}")]
    InvalidCommand(&'static str),
    #[error("RCON protocol error: {0}")]
    Protocol(String),
    #[error("RCON response exceeds the {limit} byte limit")]
    ResponseTooLarge { limit: usize },
    #[error("the server closed the RCON connection")]
    Disconnected,
    #[error("RCON I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl RconError {
    /// `true` when reconnecting may help (as opposed to a wrong password or an invalid command).
    pub fn is_connection_error(&self) -> bool {
        matches!(
            self,
            Self::ConnectionRefused { .. }
                | Self::Unreachable { .. }
                | Self::Timeout(_)
                | Self::Disconnected
                | Self::Io(_)
                | Self::Protocol(_)
        )
    }
}

impl Localize for RconError {
    fn message(&self) -> Message {
        let addr = |host: &str, port: u16| format!("{host}:{port}");
        match self {
            Self::InvalidAddress { host, port } => {
                Message::new("servers-rcon-invalid-address").arg("address", addr(host, *port))
            }
            Self::ConnectionRefused { host, port } => {
                Message::new("servers-rcon-connection-refused").arg("address", addr(host, *port))
            }
            Self::Unreachable { host, port, .. } => {
                Message::new("servers-rcon-unreachable").arg("address", addr(host, *port))
            }
            Self::Timeout(op) => Message::new("servers-rcon-timeout").arg("operation", op.as_str()),
            Self::AuthFailed => Message::new("servers-rcon-auth-failed"),
            Self::CommandTooLong { len, max } => Message::new("servers-rcon-command-too-long")
                .arg("length", u64::try_from(*len).unwrap_or(u64::MAX))
                .arg("max", u64::try_from(*max).unwrap_or(u64::MAX)),
            Self::InvalidCommand(_) => Message::new("servers-rcon-invalid-command"),
            Self::Protocol(_) => Message::new("servers-rcon-protocol"),
            Self::ResponseTooLarge { .. } => Message::new("servers-rcon-response-too-large"),
            Self::Disconnected => Message::new("servers-rcon-disconnected"),
            Self::Io(_) => Message::new("servers-rcon-io"),
        }
    }
}
