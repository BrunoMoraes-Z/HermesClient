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
        })
    }
}
