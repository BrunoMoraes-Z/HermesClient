//! Errors of the tunnel layer.

use hermes_core::{Localize, Message};
use hermes_store::{SecretError, StoreError};

#[derive(Debug, thiserror::Error)]
pub enum TunnelError {
    /// The iroh endpoint could not be created (no usable network interface, socket error).
    #[error("could not start the peer-to-peer endpoint: {0}")]
    Bind(String),
    /// Nothing accepts connections on the LAN port of this PC.
    #[error("nothing is listening on 127.0.0.1:{0}")]
    PortUnreachable(u16),
    #[error("invalid LAN port {0}")]
    InvalidPort(u32),
    /// This node already hosts a world.
    #[error("a world is already being shared")]
    AlreadyHosting,
    /// No free local port for the guest listener.
    #[error("no free local port for the game to connect to")]
    NoLocalPort,
    #[error("local listener failed: {0}")]
    Listen(#[source] std::io::Error),
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The stored identity is not a valid key (it is replaced by a new one only on request).
    #[error("stored share identity is corrupted")]
    CorruptIdentity,
    #[error("background task failed")]
    Task,
}

impl Localize for TunnelError {
    fn message(&self) -> Message {
        match self {
            TunnelError::Bind(_) => Message::new("tunnel-bind-failed"),
            TunnelError::PortUnreachable(port) => Message::new("tunnel-port-unreachable").arg("port", port.to_string()),
            TunnelError::InvalidPort(_) => Message::new("tunnel-port-invalid"),
            TunnelError::AlreadyHosting => Message::new("tunnel-already-hosting"),
            TunnelError::NoLocalPort | TunnelError::Listen(_) => Message::new("tunnel-no-local-port"),
            TunnelError::Secret(e) => e.message(),
            TunnelError::Store(e) => e.message(),
            TunnelError::CorruptIdentity => Message::new("tunnel-identity-corrupt"),
            TunnelError::Task => Message::new("tunnel-internal"),
        }
    }
}
