//! Wire protocol over iroh (ALPN [`ALPN`]).
//!
//! 1. The guest opens the **control** bidirectional stream and sends `Hello`:
//!    `magic "HSW1" | invite secret [16] | nickname length u8 | nickname (UTF-8)`.
//! 2. The host answers with one status byte ([`Reply`]). `Pending` is followed later by a
//!    second status byte (accepted or rejected) once the host decides.
//! 3. Each Minecraft TCP connection of the guest is a new bidirectional stream that starts
//!    with [`STREAM_TCP`]; after it the bytes are forwarded unchanged in both directions.
//!
//! The host ends a connection with an application close code ([`CloseCode`]) that tells the
//! guest whether reconnecting makes sense.

use std::time::Duration;

use iroh::endpoint::VarInt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub(crate) const ALPN: &[u8] = b"hermes/share-world/1";
const MAGIC: &[u8; 4] = b"HSW1";
pub(crate) const STREAM_TCP: u8 = 1;
/// Longest nickname, in characters (Minecraft names are at most 16).
pub const MAX_NICKNAME_CHARS: usize = 32;
const MAX_NICKNAME_BYTES: usize = 128;
/// Time the guest has to send its `Hello`.
pub(crate) const HELLO_TIMEOUT: Duration = Duration::from_secs(15);

/// Why the host refuses a guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    /// The invite secret does not match (wrong or replaced code).
    BadSecret,
    Blocked,
    /// The host declined a pending request.
    Declined,
    /// This peer is not sharing a world now.
    NotHosting,
    /// Malformed hello or unsupported protocol.
    BadRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reply {
    Accepted,
    Pending,
    Rejected(RejectReason),
}

impl Reply {
    fn to_byte(self) -> u8 {
        match self {
            Reply::Accepted => 0,
            Reply::Pending => 1,
            Reply::Rejected(RejectReason::BadSecret) => 10,
            Reply::Rejected(RejectReason::Blocked) => 11,
            Reply::Rejected(RejectReason::Declined) => 12,
            Reply::Rejected(RejectReason::NotHosting) => 13,
            Reply::Rejected(RejectReason::BadRequest) => 14,
        }
    }

    fn from_byte(b: u8) -> Self {
        match b {
            0 => Reply::Accepted,
            1 => Reply::Pending,
            10 => Reply::Rejected(RejectReason::BadSecret),
            11 => Reply::Rejected(RejectReason::Blocked),
            12 => Reply::Rejected(RejectReason::Declined),
            13 => Reply::Rejected(RejectReason::NotHosting),
            _ => Reply::Rejected(RejectReason::BadRequest),
        }
    }
}

/// Application close codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseCode {
    /// Normal end (guest disconnected).
    Normal,
    Kicked,
    Blocked,
    /// Handshake refused (see the reply byte).
    Rejected,
    /// The host stopped sharing.
    HostStopped,
    /// The same peer connected again; this older connection is replaced.
    Replaced,
}

impl CloseCode {
    pub(crate) fn code(self) -> VarInt {
        VarInt::from_u32(match self {
            CloseCode::Normal => 0,
            CloseCode::Kicked => 1,
            CloseCode::Blocked => 2,
            CloseCode::Rejected => 3,
            CloseCode::HostStopped => 4,
            CloseCode::Replaced => 5,
        })
    }

    pub(crate) fn from_code(code: VarInt) -> Option<Self> {
        Some(match code.into_inner() {
            0 => CloseCode::Normal,
            1 => CloseCode::Kicked,
            2 => CloseCode::Blocked,
            3 => CloseCode::Rejected,
            4 => CloseCode::HostStopped,
            5 => CloseCode::Replaced,
            _ => return None,
        })
    }
}

/// Trims and checks a nickname: 1..=[`MAX_NICKNAME_CHARS`] characters, no control characters.
pub fn validate_nickname(raw: &str) -> Option<String> {
    let nick = raw.trim();
    let count = nick.chars().count();
    if count == 0 || count > MAX_NICKNAME_CHARS || nick.chars().any(char::is_control) {
        return None;
    }
    Some(nick.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hello {
    pub secret: [u8; 16],
    pub nickname: String,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum ProtocolError {
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("malformed message")]
    Malformed,
}

pub(crate) async fn write_hello<W: AsyncWrite + Unpin>(w: &mut W, hello: &Hello) -> std::io::Result<()> {
    let nick = hello.nickname.as_bytes();
    let len = nick.len().min(MAX_NICKNAME_BYTES);
    let mut buf = Vec::with_capacity(4 + 16 + 1 + len);
    buf.extend_from_slice(MAGIC);
    buf.extend_from_slice(&hello.secret);
    buf.push(len as u8);
    buf.extend_from_slice(&nick[..len]);
    w.write_all(&buf).await?;
    w.flush().await
}

pub(crate) async fn read_hello<R: AsyncRead + Unpin>(r: &mut R) -> Result<Hello, ProtocolError> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).await?;
    if &magic != MAGIC {
        return Err(ProtocolError::Malformed);
    }
    let mut secret = [0u8; 16];
    r.read_exact(&mut secret).await?;
    let len = usize::from(r.read_u8().await?);
    if len > MAX_NICKNAME_BYTES {
        return Err(ProtocolError::Malformed);
    }
    let mut nick = vec![0u8; len];
    r.read_exact(&mut nick).await?;
    let nickname = String::from_utf8(nick).ok().and_then(|n| validate_nickname(&n)).ok_or(ProtocolError::Malformed)?;
    Ok(Hello { secret, nickname })
}

pub(crate) async fn write_reply<W: AsyncWrite + Unpin>(w: &mut W, reply: Reply) -> std::io::Result<()> {
    w.write_all(&[reply.to_byte()]).await?;
    w.flush().await
}

pub(crate) async fn read_reply<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<Reply> {
    Ok(Reply::from_byte(r.read_u8().await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hello_roundtrip() {
        let hello = Hello { secret: [5; 16], nickname: "Ana_Bia".into() };
        let mut buf = Vec::new();
        write_hello(&mut buf, &hello).await.unwrap();
        assert_eq!(read_hello(&mut buf.as_slice()).await.unwrap(), hello);
    }

    #[tokio::test]
    async fn hello_rejects_bad_input() {
        assert!(read_hello(&mut &b"XXXX"[..]).await.is_err());
        let mut buf = Vec::new();
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&[0; 16]);
        buf.push(0);
        assert!(matches!(read_hello(&mut buf.as_slice()).await, Err(ProtocolError::Malformed)));
        let mut buf = Vec::new();
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&[0; 16]);
        buf.push(200);
        assert!(matches!(read_hello(&mut buf.as_slice()).await, Err(ProtocolError::Malformed)));
    }

    #[test]
    fn replies_and_codes_roundtrip() {
        for r in [
            Reply::Accepted,
            Reply::Pending,
            Reply::Rejected(RejectReason::BadSecret),
            Reply::Rejected(RejectReason::Blocked),
            Reply::Rejected(RejectReason::Declined),
            Reply::Rejected(RejectReason::NotHosting),
            Reply::Rejected(RejectReason::BadRequest),
        ] {
            assert_eq!(Reply::from_byte(r.to_byte()), r);
        }
        for c in [
            CloseCode::Normal,
            CloseCode::Kicked,
            CloseCode::Blocked,
            CloseCode::Rejected,
            CloseCode::HostStopped,
            CloseCode::Replaced,
        ] {
            assert_eq!(CloseCode::from_code(c.code()), Some(c));
        }
    }

    #[test]
    fn nicknames() {
        assert_eq!(validate_nickname("  Bruno_MC "), Some("Bruno_MC".into()));
        assert_eq!(validate_nickname(""), None);
        assert_eq!(validate_nickname("a\nb"), None);
        assert_eq!(validate_nickname(&"x".repeat(33)), None);
        assert_eq!(validate_nickname("Ação"), Some("Ação".into()));
    }
}
