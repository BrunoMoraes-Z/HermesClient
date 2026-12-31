use hermes_core::{Localize, Message};

#[derive(Debug, thiserror::Error)]
pub enum BedrockError {
    #[error("Bedrock Edition is only supported on Windows")]
    Unsupported,
    #[error("Minecraft for Windows is not installed")]
    NotInstalled,
    #[error("Minecraft for Windows is already running")]
    AlreadyRunning,
    #[error("could not open {uri}: {reason}")]
    Open { uri: String, reason: String },
    #[error("the game process did not appear")]
    NotStarted,
    #[error("invalid server name")]
    ServerName,
    #[error("invalid server address")]
    ServerAddress,
    #[error("the server list changed since it was read")]
    ServerListChanged,
    #[error("the server list has lines Hermes does not understand")]
    ServerListUnreadable,
    #[error("could not write the server list: {0}")]
    ServerListWrite(String),
    #[error("the server list cannot change while the game is open")]
    ServerListInUse,
}

pub type Result<T> = std::result::Result<T, BedrockError>;

impl Localize for BedrockError {
    fn message(&self) -> Message {
        Message::new(match self {
            Self::Unsupported => "bedrock-error-unsupported",
            Self::NotInstalled => "bedrock-error-not-installed",
            Self::AlreadyRunning => "bedrock-error-already-running",
            Self::Open { .. } => "bedrock-error-open",
            Self::NotStarted => "bedrock-error-not-started",
            Self::ServerName => "bedrock-error-server-name",
            Self::ServerAddress => "bedrock-error-server-address",
            Self::ServerListChanged => "bedrock-error-server-list-changed",
            Self::ServerListUnreadable => "bedrock-error-server-list-unreadable",
            Self::ServerListWrite(_) => "bedrock-error-server-list-write",
            Self::ServerListInUse => "bedrock-error-server-list-in-use",
        })
    }
}
