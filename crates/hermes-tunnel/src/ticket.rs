//! Invite ticket: `hermes1` + lowercase base32 (no padding) of
//!
//! ```text
//! version u8 (= 1) | host endpoint id [32] | invite secret [16] | address count u8 | addresses…
//! address = 0 | ipv4 [4] | port u16be
//!         | 1 | ipv6 [16] | port u16be
//!         | 2 | len u16be | relay URL (UTF-8, ≤ 512 bytes)
//! ```
//!
//! The host publishes tickets without addresses (stable, and they do not reveal its IP): the
//! guest finds the host through iroh's address lookup. Addresses are optional hints (tests,
//! networks without the lookup service).
//!
//! The ticket contains the invite secret: it is shown to the user, never logged (`Debug` masks
//! it).

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;

use data_encoding::BASE32_NOPAD;
use hermes_core::{Localize, Message};
use iroh::{EndpointAddr, EndpointId, RelayUrl, TransportAddr};

use crate::peer::PeerId;

pub const TICKET_PREFIX: &str = "hermes1";
const TICKET_VERSION: u8 = 1;
/// Longest ticket text accepted (a pasted text far larger than any ticket is not one).
const MAX_TICKET_CHARS: usize = 4096;
const MAX_ADDRS: usize = 16;
const MAX_RELAY_URL: usize = 512;

/// The 128-bit secret a guest must present. "New code" replaces it; peers already connected
/// stay connected.
#[derive(Clone, PartialEq, Eq)]
pub struct InviteSecret([u8; 16]);

impl InviteSecret {
    pub const LEN: usize = 16;

    /// A new random secret (OS CSPRNG).
    pub fn generate() -> Self {
        let mut bytes = [0u8; 16];
        // The OS random source failing is not recoverable for a security token: fall back to
        // a key derived from a fresh iroh secret key, which uses its own CSPRNG.
        if getrandom::fill(&mut bytes).is_err() {
            let key = iroh::SecretKey::generate();
            bytes.copy_from_slice(&key.to_bytes()[..16]);
        }
        Self(bytes)
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Hex form, for the secret store.
    pub fn to_hex(&self) -> String {
        data_encoding::HEXLOWER.encode(&self.0)
    }

    pub fn from_hex(s: &str) -> Option<Self> {
        let bytes = data_encoding::HEXLOWER_PERMISSIVE.decode(s.trim().as_bytes()).ok()?;
        Some(Self(bytes.try_into().ok()?))
    }

    /// Constant-time comparison (the secret is checked against untrusted input).
    pub fn matches(&self, other: &[u8; 16]) -> bool {
        self.0.iter().zip(other).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }
}

impl fmt::Debug for InviteSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InviteSecret(********)")
    }
}

/// A parsed invite.
#[derive(Clone, PartialEq, Eq)]
pub struct Ticket {
    pub host: PeerId,
    pub secret: InviteSecret,
    /// Optional address hints.
    pub addrs: Vec<TransportAddr>,
}

impl fmt::Debug for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ticket").field("host", &self.host).field("addrs", &self.addrs.len()).finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TicketError {
    #[error("ticket is empty")]
    Empty,
    #[error("not a Hermes invite (wrong prefix)")]
    WrongPrefix,
    #[error("ticket is too long")]
    TooLong,
    #[error("ticket is not valid base32")]
    Encoding,
    #[error("ticket version {0} is not supported")]
    UnsupportedVersion(u8),
    #[error("ticket is truncated or malformed")]
    Malformed,
}

impl Localize for TicketError {
    fn message(&self) -> Message {
        match self {
            TicketError::Empty => Message::new("tunnel-ticket-empty"),
            TicketError::UnsupportedVersion(_) => Message::new("tunnel-ticket-newer"),
            TicketError::WrongPrefix | TicketError::TooLong | TicketError::Encoding | TicketError::Malformed => {
                Message::new("tunnel-ticket-invalid")
            }
        }
    }
}

impl Ticket {
    pub fn new(host: PeerId, secret: InviteSecret) -> Self {
        Self { host, secret, addrs: Vec::new() }
    }

    pub fn with_addrs(mut self, addrs: impl IntoIterator<Item = TransportAddr>) -> Self {
        self.addrs = addrs.into_iter().take(MAX_ADDRS).collect();
        self
    }

    pub(crate) fn endpoint_addr(&self) -> EndpointAddr {
        EndpointAddr::from_parts(self.host.endpoint_id(), self.addrs.iter().cloned())
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64);
        out.push(TICKET_VERSION);
        out.extend_from_slice(self.host.endpoint_id().as_bytes());
        out.extend_from_slice(self.secret.as_bytes());
        let addrs: Vec<&TransportAddr> = self
            .addrs
            .iter()
            .filter(|a| match a {
                TransportAddr::Relay(url) => url.as_str().len() <= MAX_RELAY_URL,
                TransportAddr::Ip(_) => true,
                _ => false,
            })
            .take(MAX_ADDRS)
            .collect();
        out.push(addrs.len() as u8);
        for addr in addrs {
            match addr {
                TransportAddr::Ip(SocketAddr::V4(a)) => {
                    out.push(0);
                    out.extend_from_slice(&a.ip().octets());
                    out.extend_from_slice(&a.port().to_be_bytes());
                }
                TransportAddr::Ip(SocketAddr::V6(a)) => {
                    out.push(1);
                    out.extend_from_slice(&a.ip().octets());
                    out.extend_from_slice(&a.port().to_be_bytes());
                }
                TransportAddr::Relay(url) => {
                    let s = url.as_str().as_bytes();
                    out.push(2);
                    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
                    out.extend_from_slice(s);
                }
                _ => {}
            }
        }
        out
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, TicketError> {
        let mut r = Reader(bytes);
        let version = r.u8()?;
        if version != TICKET_VERSION {
            return Err(TicketError::UnsupportedVersion(version));
        }
        let id: [u8; 32] = r.array()?;
        let host = EndpointId::from_bytes(&id).map_err(|_| TicketError::Malformed)?;
        let secret = InviteSecret(r.array()?);
        let count = usize::from(r.u8()?);
        if count > MAX_ADDRS {
            return Err(TicketError::Malformed);
        }
        let mut addrs = Vec::with_capacity(count);
        for _ in 0..count {
            let addr = match r.u8()? {
                0 => {
                    let ip: [u8; 4] = r.array()?;
                    TransportAddr::Ip(SocketAddr::new(Ipv4Addr::from(ip).into(), r.u16()?))
                }
                1 => {
                    let ip: [u8; 16] = r.array()?;
                    TransportAddr::Ip(SocketAddr::new(Ipv6Addr::from(ip).into(), r.u16()?))
                }
                2 => {
                    let len = usize::from(r.u16()?);
                    if len > MAX_RELAY_URL {
                        return Err(TicketError::Malformed);
                    }
                    let text = std::str::from_utf8(r.take(len)?).map_err(|_| TicketError::Malformed)?;
                    let url = RelayUrl::from_str(text).map_err(|_| TicketError::Malformed)?;
                    TransportAddr::Relay(url)
                }
                _ => return Err(TicketError::Malformed),
            };
            addrs.push(addr);
        }
        if !r.0.is_empty() {
            return Err(TicketError::Malformed);
        }
        Ok(Self { host: PeerId(host), secret, addrs })
    }
}

impl fmt::Display for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(TICKET_PREFIX)?;
        f.write_str(&BASE32_NOPAD.encode(&self.to_bytes()).to_ascii_lowercase())
    }
}

impl FromStr for Ticket {
    type Err = TicketError;

    /// Accepts surrounding text noise from copy and paste: whitespace anywhere (line breaks) and
    /// any letter case.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.len() > MAX_TICKET_CHARS {
            return Err(TicketError::TooLong);
        }
        let compact: String = s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
        if compact.is_empty() {
            return Err(TicketError::Empty);
        }
        let body = compact.strip_prefix(TICKET_PREFIX).ok_or(TicketError::WrongPrefix)?;
        let bytes = BASE32_NOPAD.decode(body.to_ascii_uppercase().as_bytes()).map_err(|_| TicketError::Encoding)?;
        Self::from_bytes(&bytes)
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], TicketError> {
        if self.0.len() < n {
            return Err(TicketError::Malformed);
        }
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8, TicketError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, TicketError> {
        Ok(u16::from_be_bytes(self.array()?))
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], TicketError> {
        self.take(N)?.try_into().map_err(|_| TicketError::Malformed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host() -> PeerId {
        PeerId(iroh::SecretKey::from_bytes(&[7; 32]).public())
    }

    #[test]
    fn roundtrip_without_addrs() {
        let t = Ticket::new(host(), InviteSecret::from_bytes([3; 16]));
        let text = t.to_string();
        assert!(text.starts_with(TICKET_PREFIX));
        assert_eq!(text, text.to_ascii_lowercase());
        assert_eq!(text.parse::<Ticket>().unwrap(), t);
    }

    #[test]
    fn roundtrip_with_addrs() {
        let relay: RelayUrl = "https://relay.example.com./".parse().unwrap();
        let t = Ticket::new(host(), InviteSecret::generate()).with_addrs([
            TransportAddr::Ip("127.0.0.1:4433".parse().unwrap()),
            TransportAddr::Ip("[::1]:9".parse().unwrap()),
            TransportAddr::Relay(relay),
        ]);
        assert_eq!(t.to_string().parse::<Ticket>().unwrap(), t);
    }

    #[test]
    fn tolerates_paste_noise() {
        let t = Ticket::new(host(), InviteSecret::from_bytes([9; 16]));
        let text = t.to_string();
        let (a, b) = text.split_at(20);
        let noisy = format!("  {}\r\n {} \n", a.to_ascii_uppercase(), b);
        assert_eq!(noisy.parse::<Ticket>().unwrap(), t);
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!("".parse::<Ticket>(), Err(TicketError::Empty));
        assert_eq!("   ".parse::<Ticket>(), Err(TicketError::Empty));
        assert_eq!("dumbpipeabc".parse::<Ticket>(), Err(TicketError::WrongPrefix));
        assert_eq!("hermes1!!!!".parse::<Ticket>(), Err(TicketError::Encoding));
        assert_eq!("hermes1ae".parse::<Ticket>(), Err(TicketError::Malformed));
        let long = "hermes1".to_owned() + &"a".repeat(5000);
        assert_eq!(long.parse::<Ticket>(), Err(TicketError::TooLong));
    }

    #[test]
    fn rejects_truncated_and_trailing() {
        let t = Ticket::new(host(), InviteSecret::from_bytes([1; 16]))
            .with_addrs([TransportAddr::Ip("10.0.0.1:1".parse().unwrap())]);
        let bytes = t.to_bytes();
        for n in 0..bytes.len() {
            assert!(Ticket::from_bytes(&bytes[..n]).is_err(), "prefix of {n} bytes accepted");
        }
        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(Ticket::from_bytes(&extra), Err(TicketError::Malformed));
    }

    #[test]
    fn rejects_other_versions() {
        let mut bytes = Ticket::new(host(), InviteSecret::from_bytes([1; 16])).to_bytes();
        bytes[0] = 2;
        assert_eq!(Ticket::from_bytes(&bytes), Err(TicketError::UnsupportedVersion(2)));
    }

    #[test]
    fn secret_hex_and_compare() {
        let s = InviteSecret::generate();
        assert_eq!(InviteSecret::from_hex(&s.to_hex()), Some(s.clone()));
        assert!(s.matches(s.as_bytes()));
        assert!(!s.matches(&[0; 16]) || s.as_bytes() == &[0; 16]);
        assert_eq!(format!("{s:?}"), "InviteSecret(********)");
        assert_eq!(InviteSecret::from_hex("abc"), None);
    }
}
