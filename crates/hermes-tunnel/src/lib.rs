//! Share world: a transparent peer-to-peer TCP tunnel between a Minecraft world opened to LAN
//! and remote players, built on [iroh] (QUIC with hole punching and an encrypted relay
//! fallback).
//!
//! - The **host** runs a [`HostSession`]: every remote player that presents the current invite
//!   secret gets a QUIC connection, and every Minecraft TCP connection of that player becomes
//!   one bidirectional stream, forwarded to `127.0.0.1:<LAN port>`.
//! - The **guest** runs a [`GuestSession`]: a TCP listener on `127.0.0.1` (only) that the game
//!   connects to like any server; each accepted connection opens a stream to the host.
//!
//! Both roles share one [`ShareNode`] (one iroh endpoint, one persisted identity), so the peer
//! ID a host blocks is stable across sessions of that guest.
//!
//! The crate has no UI: sessions publish snapshots through `tokio::sync::watch` channels and
//! errors are typed ([`TunnelError`], [`GuestFailure`]) and localizable.

mod blocklist;
mod error;
mod forward;
mod guest;
mod host;
mod identity;
mod lan;
mod node;
mod peer;
mod protocol;
mod ticket;

pub use blocklist::{BlockedPeer, Blocklist};
pub use error::TunnelError;
pub use guest::{DEFAULT_GUEST_PORT, GuestFailure, GuestOptions, GuestPhase, GuestSession, GuestSnapshot};
pub use host::{HostOptions, HostSession, HostSnapshot, PeerInfo, PendingPeer};
pub use identity::{
    IDENTITY_SECRET_KEY, INVITE_SECRET_KEY, load_invite_secret, load_or_create_identity, save_invite_secret,
};
pub use lan::{detect_lan_port, probe_port};
pub use node::{NodeConfig, RelayChoice, RelayState, ShareNode};
pub use peer::{PathKind, PeerId};
pub use protocol::{MAX_NICKNAME_CHARS, validate_nickname};
pub use ticket::{InviteSecret, TICKET_PREFIX, Ticket, TicketError};
