//! The LAN port of a world opened to LAN.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

/// Log messages of the integrated server that carry the LAN port, by game era:
/// `Started serving on 51234` (1.13+), `Local game hosted on port 51234` (the chat text, also
/// logged by some versions) and `Started on 51234` (1.7–1.12).
const MARKERS: [&str; 3] = ["Started serving on ", "Local game hosted on port ", "Started on "];

/// Extracts the LAN port from a game log message (the text after the `[time] [thread/LEVEL]:`
/// prefix, or a whole raw line).
pub fn detect_lan_port(text: &str) -> Option<u16> {
    for marker in MARKERS {
        if let Some(pos) = text.rfind(marker) {
            let rest = &text[pos + marker.len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            // The port must end the message (ignoring trailing punctuation/whitespace).
            let tail = rest[digits.len()..].trim_end_matches(|c: char| c.is_whitespace() || c == '.' || c == '!');
            if digits.is_empty() || digits.len() > 5 || !tail.is_empty() {
                continue;
            }
            if let Ok(port) = digits.parse::<u16>()
                && port != 0
            {
                return Some(port);
            }
        }
    }
    None
}

/// Whether something accepts TCP connections on `127.0.0.1:port`.
pub async fn probe_port(port: u16) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    matches!(tokio::time::timeout(Duration::from_secs(3), tokio::net::TcpStream::connect(addr)).await, Ok(Ok(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_ports() {
        assert_eq!(detect_lan_port("Started serving on 52814"), Some(52814));
        assert_eq!(detect_lan_port("[22:01:13] [Server thread/INFO]: Started serving on 61234"), Some(61234));
        assert_eq!(detect_lan_port("[CHAT] Local game hosted on port 25565"), Some(25565));
        assert_eq!(detect_lan_port("Started on 4445"), Some(4445));
        assert_eq!(detect_lan_port("Local game hosted on port 1234."), Some(1234));
    }

    #[test]
    fn ignores_other_lines() {
        assert_eq!(detect_lan_port("Starting minecraft server version 1.21.4"), None);
        assert_eq!(detect_lan_port("Started on 0"), None);
        assert_eq!(detect_lan_port("Started on 99999"), None);
        assert_eq!(detect_lan_port("Started on 1234 things"), None);
        assert_eq!(detect_lan_port("Started serving on "), None);
    }

    #[tokio::test]
    async fn probes() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(probe_port(port).await);
        drop(listener);
        assert!(!probe_port(port).await);
    }
}
