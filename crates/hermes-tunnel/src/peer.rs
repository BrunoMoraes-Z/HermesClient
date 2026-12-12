//! Peer identity and connection path.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use iroh::EndpointId;
use iroh::endpoint::Connection;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The iroh endpoint ID of a peer (its public key). Kick and block act on it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PeerId(pub(crate) EndpointId);

impl PeerId {
    /// Short form for display (`k7f3a9c2`), not unique enough to identify a peer.
    pub fn short(&self) -> String {
        self.0.fmt_short().to_string()
    }

    pub(crate) fn endpoint_id(&self) -> EndpointId {
        self.0
    }
}

impl From<EndpointId> for PeerId {
    fn from(id: EndpointId) -> Self {
        Self(id)
    }
}

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Debug for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PeerId({})", self.short())
    }
}

/// Error parsing a [`PeerId`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid peer id")]
pub struct InvalidPeerId;

impl FromStr for PeerId {
    type Err = InvalidPeerId;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        EndpointId::from_str(s.trim()).map(Self).map_err(|_| InvalidPeerId)
    }
}

impl Serialize for PeerId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PeerId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// How the data of a connection currently travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PathKind {
    /// Peer to peer (hole punched or reachable address).
    Direct,
    /// Through an (end-to-end encrypted) relay server.
    Relay,
    /// Not known yet (handshake in progress).
    #[default]
    Unknown,
}

/// Path and round-trip time of the path currently selected for application data.
pub(crate) fn sample_path(conn: &Connection) -> (PathKind, Option<Duration>) {
    let paths = conn.paths();
    for path in paths.iter() {
        if path.is_selected() {
            let kind = if path.is_relay() { PathKind::Relay } else { PathKind::Direct };
            return (kind, Some(path.rtt()));
        }
    }
    (PathKind::Unknown, None)
}
