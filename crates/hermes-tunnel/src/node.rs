//! The iroh endpoint shared by the host and guest roles.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, RelayMode, SecretKey, TransportAddr, Watcher};
use tokio::task::JoinHandle;

use crate::error::TunnelError;
use hermes_store::SecretStore;

use crate::host::{self, HostShared};
use crate::identity::load_or_create_identity;
use crate::peer::PeerId;
use crate::protocol::ALPN;

/// Which relay servers the node uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RelayChoice {
    /// n0's public relays and address lookup (production).
    #[default]
    Default,
    /// No relays, no address lookup: only addresses in the ticket work (tests, LAN).
    Disabled,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NodeConfig {
    pub relay: RelayChoice,
    /// Bind the QUIC socket to `127.0.0.1` only (tests).
    pub loopback_only: bool,
}

/// Connection to the node's home relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayState {
    Connected,
    /// Still picking/connecting to a relay.
    Connecting,
    /// No relay reachable: only direct connections can work.
    Unavailable,
    /// Relays are turned off ([`RelayChoice::Disabled`]).
    Disabled,
}

pub(crate) struct NodeInner {
    pub(crate) endpoint: Endpoint,
    pub(crate) relay: RelayChoice,
    pub(crate) host: Mutex<Option<Arc<HostShared>>>,
    accept_task: Mutex<Option<JoinHandle<()>>>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Only plain data behind these locks: a panic elsewhere cannot leave it inconsistent.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl NodeInner {
    pub(crate) fn id(&self) -> PeerId {
        PeerId(self.endpoint.id())
    }

    pub(crate) fn relay_state(&self) -> RelayState {
        if self.relay == RelayChoice::Disabled {
            return RelayState::Disabled;
        }
        let mut watcher = self.endpoint.home_relay_status();
        let list = watcher.get();
        if list.iter().any(|s| s.is_connected()) {
            RelayState::Connected
        } else if list.iter().any(|s| s.last_error().is_some()) {
            RelayState::Unavailable
        } else {
            RelayState::Connecting
        }
    }
}

/// One iroh endpoint with this PC's persisted identity. Cheap to clone.
#[derive(Clone)]
pub struct ShareNode {
    pub(crate) inner: Arc<NodeInner>,
}

impl std::fmt::Debug for ShareNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShareNode").field("id", &self.inner.id()).finish_non_exhaustive()
    }
}

impl ShareNode {
    /// Binds the endpoint. Must run inside a tokio runtime.
    pub async fn bind(secret: SecretKey, config: NodeConfig) -> Result<Self, TunnelError> {
        let builder = match config.relay {
            RelayChoice::Default => Endpoint::builder(presets::N0),
            RelayChoice::Disabled => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled),
        };
        let mut builder = builder.secret_key(secret).alpns(vec![ALPN.to_vec()]);
        if config.loopback_only {
            builder = builder
                .clear_ip_transports()
                .bind_addr((Ipv4Addr::LOCALHOST, 0))
                .map_err(|e| TunnelError::Bind(e.to_string()))?;
        }
        let endpoint = builder.bind().await.map_err(|e| TunnelError::Bind(e.to_string()))?;
        let inner = Arc::new(NodeInner {
            endpoint: endpoint.clone(),
            relay: config.relay,
            host: Mutex::new(None),
            accept_task: Mutex::new(None),
        });
        let task = tokio::spawn(accept_loop(endpoint, Arc::downgrade(&inner)));
        *lock(&inner.accept_task) = Some(task);
        Ok(Self { inner })
    }

    /// Binds with the identity kept in `store` (created on first use), or a throwaway one
    /// without a store (mock mode, tests).
    pub async fn open(store: Option<Arc<dyn SecretStore>>, config: NodeConfig) -> Result<Self, TunnelError> {
        let key = match store {
            Some(store) => tokio::task::spawn_blocking(move || load_or_create_identity(store.as_ref()))
                .await
                .map_err(|_| TunnelError::Task)??,
            None => SecretKey::generate(),
        };
        Self::bind(key, config).await
    }

    /// This PC's peer ID (stable while the stored identity is kept).
    pub fn id(&self) -> PeerId {
        self.inner.id()
    }

    pub fn relay_state(&self) -> RelayState {
        self.inner.relay_state()
    }

    /// The local socket addresses, as ticket hints (tests, LAN).
    pub fn local_addrs(&self) -> Vec<TransportAddr> {
        self.inner.endpoint.bound_sockets().into_iter().map(TransportAddr::Ip).collect()
    }

    /// Whether a world is being shared through this node.
    pub fn is_hosting(&self) -> bool {
        lock(&self.inner.host).is_some()
    }

    /// Stops hosting, drops every connection and closes the endpoint.
    pub async fn shutdown(&self) {
        let host = lock(&self.inner.host).take();
        if let Some(h) = host {
            h.stop();
        }
        if let Some(task) = lock(&self.inner.accept_task).take() {
            task.abort();
        }
        self.inner.endpoint.close().await;
    }
}

async fn accept_loop(endpoint: Endpoint, node: Weak<NodeInner>) {
    while let Some(incoming) = endpoint.accept().await {
        let node = node.clone();
        tokio::spawn(async move {
            let conn: Connection = match incoming.await {
                Ok(c) => c,
                Err(e) => {
                    tracing::debug!(error = %e, "share world: incoming connection failed");
                    return;
                }
            };
            if conn.alpn() != ALPN {
                conn.close(0u32.into(), b"unsupported protocol");
                return;
            }
            let host = node.upgrade().and_then(|n| lock(&n.host).clone());
            match host {
                Some(h) => h.handle_connection(conn).await,
                None => host::refuse_not_hosting(conn).await,
            }
        });
    }
}
