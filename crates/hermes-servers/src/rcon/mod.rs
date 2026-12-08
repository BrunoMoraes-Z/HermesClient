//! Minecraft RCON client (Source RCON protocol over TCP).
//!
//! Wire format (little-endian): `length: i32` (bytes after this field), `request id: i32`,
//! `type: i32`, body (UTF-8), two NUL bytes. Types: `3` = login, `2` = command (and the login
//! reply), `0` = response.
//!
//! Minecraft specifics handled here:
//! - the server reads each request with a single 1460-byte `read()`: a request body over 1446
//!   bytes, or two requests that arrive in the same read, make it drop the connection. Commands
//!   are therefore limited to [`RconConfig::max_command_bytes`] and the end-of-response
//!   sentinel is only sent after the first response packet arrived;
//! - responses over 4096 bytes are split into several packets with the same id. The end is
//!   detected with the sentinel trick: after the first fragment a packet of type `0` (which
//!   the server answers with "Unknown request 0") is sent with a new id; its reply arrives
//!   after every fragment of the command, so it marks the end of the response;
//! - a wrong password is answered with id `-1`.
//!
//! RCON is not encrypted. [`RconClient::network_scope`] / [`crate::NetworkScope`] tell the
//! UI when to warn.

mod client;
mod error;
mod packet;

pub use client::{DEFAULT_PORT, FragmentStrategy, RconClient, RconConfig, RconResponse};
pub use error::{RconError, RconOperation};
