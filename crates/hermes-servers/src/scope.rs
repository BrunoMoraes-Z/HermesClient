//! Where a host lives on the network, so the UI can warn before sending secrets in clear text.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::{Deserialize, Serialize};

/// Network scope of a host.
///
/// RCON has no encryption: the password and every command travel in clear text. The UI should
/// warn when [`NetworkScope::plaintext_warning`] is `true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NetworkScope {
    /// `127.0.0.0/8`, `::1`, `localhost`.
    Loopback,
    /// RFC 1918 (`10/8`, `172.16/12`, `192.168/16`), link-local (`169.254/16`, `fe80::/10`) and
    /// IPv6 unique local addresses (`fc00::/7`).
    Private,
    /// Any other address (internet, CGNAT, ...).
    Public,
    /// A host name that was not resolved yet (the scope is known only after connecting).
    Unresolved,
}

impl NetworkScope {
    pub fn of_ip(ip: IpAddr) -> Self {
        match ip {
            IpAddr::V4(v4) => Self::of_v4(v4),
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => Self::of_v4(v4),
                None => Self::of_v6(v6),
            },
        }
    }

    fn of_v4(ip: Ipv4Addr) -> Self {
        if ip.is_loopback() {
            Self::Loopback
        } else if ip.is_private() || ip.is_link_local() {
            Self::Private
        } else {
            Self::Public
        }
    }

    fn of_v6(ip: Ipv6Addr) -> Self {
        let first = ip.segments()[0];
        if ip.is_loopback() {
            Self::Loopback
        } else if (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80 {
            Self::Private
        } else {
            Self::Public
        }
    }

    /// Scope of a host as typed by the user: an IP literal (optionally in `[...]`), `localhost`
    /// (or `*.localhost`), or a name ([`NetworkScope::Unresolved`]).
    pub fn of_host(host: &str) -> Self {
        let h = host.trim().trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = h.parse::<IpAddr>() {
            return Self::of_ip(ip);
        }
        let lower = h.trim_end_matches('.').to_ascii_lowercase();
        if lower == "localhost" || lower.ends_with(".localhost") { Self::Loopback } else { Self::Unresolved }
    }

    /// `true` for loopback and private networks.
    pub fn is_local(self) -> bool {
        matches!(self, Self::Loopback | Self::Private)
    }

    /// `true` when an unencrypted protocol (RCON) to this host should come with a warning.
    pub fn plaintext_warning(self) -> bool {
        !self.is_local()
    }

    /// The warning to show next to an RCON connection, if any (`servers-rcon-plaintext-warning`).
    pub fn rcon_warning(self) -> Option<hermes_core::Message> {
        self.plaintext_warning().then(|| hermes_core::Message::new("servers-rcon-plaintext-warning"))
    }
}

/// `true` when `host` is a loopback address or `localhost` (used for the "http only on
/// localhost" rule).
pub(crate) fn is_loopback_host(host: &str) -> bool {
    NetworkScope::of_host(host) == NetworkScope::Loopback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_hosts() {
        assert_eq!(NetworkScope::of_host("127.0.0.1"), NetworkScope::Loopback);
        assert_eq!(NetworkScope::of_host("[::1]"), NetworkScope::Loopback);
        assert_eq!(NetworkScope::of_host("LOCALHOST"), NetworkScope::Loopback);
        assert_eq!(NetworkScope::of_host("192.168.1.20"), NetworkScope::Private);
        assert_eq!(NetworkScope::of_host("10.0.0.1"), NetworkScope::Private);
        assert_eq!(NetworkScope::of_host("172.20.0.1"), NetworkScope::Private);
        assert_eq!(NetworkScope::of_host("fd12::1"), NetworkScope::Private);
        assert_eq!(NetworkScope::of_host("::ffff:192.168.0.1"), NetworkScope::Private);
        assert_eq!(NetworkScope::of_host("8.8.8.8"), NetworkScope::Public);
        assert_eq!(NetworkScope::of_host("172.32.0.1"), NetworkScope::Public);
        assert_eq!(NetworkScope::of_host("mc.example.com"), NetworkScope::Unresolved);
        assert!(NetworkScope::Public.plaintext_warning());
        assert!(NetworkScope::Unresolved.plaintext_warning());
        assert!(!NetworkScope::Private.plaintext_warning());
    }
}
