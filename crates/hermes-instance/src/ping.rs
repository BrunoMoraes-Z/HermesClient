//! Server List Ping (`docs/04` §7.3): modern protocol (1.7+) with fallback to the legacy one
//! (`FE 01`). Runs in the launcher process, outside the sandbox.

use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::error::{InstanceError, Result};

pub const DEFAULT_PORT: u16 = 25565;
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
/// Status packet limit (JSON with a base64 favicon fits comfortably).
const MAX_PACKET: usize = 2 * 1024 * 1024;

/// Address `host`, `host:port` or `[ipv6]:port`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerAddress {
    pub host: String,
    pub port: Option<u16>,
}

impl ServerAddress {
    pub fn parse(raw: &str) -> Result<Self> {
        let raw = raw.trim();
        let bad = || InstanceError::Ping(format!("invalid address: {raw}"));
        if raw.is_empty() {
            return Err(bad());
        }
        if let Some(rest) = raw.strip_prefix('[') {
            let (host, after) = rest.split_once(']').ok_or_else(bad)?;
            let port = match after.strip_prefix(':') {
                Some(p) => Some(p.parse().map_err(|_| bad())?),
                None if after.is_empty() => None,
                None => return Err(bad()),
            };
            return Ok(Self { host: host.into(), port });
        }
        match raw.matches(':').count() {
            0 => Ok(Self { host: raw.into(), port: None }),
            1 => {
                let (h, p) = raw.split_once(':').ok_or_else(bad)?;
                if h.is_empty() {
                    return Err(bad());
                }
                Ok(Self { host: h.into(), port: Some(p.parse().map_err(|_| bad())?) })
            }
            _ => Ok(Self { host: raw.into(), port: None }), // IPv6 without brackets
        }
    }
}

/// Resolves `_minecraft._tcp.<host>`. Real implementation behind the `srv` feature
/// (`HickorySrvResolver`); without it, use [`NoSrv`].
#[async_trait::async_trait]
pub trait SrvResolver: Send + Sync {
    async fn resolve(&self, host: &str) -> Option<(String, u16)>;
}

/// Does not resolve SRV (default port 25565).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoSrv;

#[async_trait::async_trait]
impl SrvResolver for NoSrv {
    async fn resolve(&self, _host: &str) -> Option<(String, u16)> {
        None
    }
}

#[cfg(feature = "srv")]
pub use hickory_impl::HickorySrvResolver;

#[cfg(feature = "srv")]
mod hickory_impl {
    use hickory_resolver::TokioResolver;

    /// SRV resolver using the system DNS configuration.
    pub struct HickorySrvResolver {
        inner: TokioResolver,
    }

    impl HickorySrvResolver {
        pub fn from_system() -> Option<Self> {
            let inner = TokioResolver::builder_tokio().ok()?.build();
            Some(Self { inner })
        }
    }

    #[async_trait::async_trait]
    impl super::SrvResolver for HickorySrvResolver {
        async fn resolve(&self, host: &str) -> Option<(String, u16)> {
            let name = format!("_minecraft._tcp.{host}.");
            let lookup = self.inner.srv_lookup(name).await.ok()?;
            let rec = lookup.iter().min_by_key(|r| (r.priority(), std::cmp::Reverse(r.weight())))?;
            let target = rec.target().to_utf8();
            Some((target.trim_end_matches('.').to_owned(), rec.port()))
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServerStatus {
    pub version_name: String,
    /// `-1` when unknown (old legacy servers).
    pub protocol: i32,
    pub players_online: i64,
    pub players_max: i64,
    pub player_sample: Vec<String>,
    /// Raw text component (string or JSON object).
    pub description: Value,
    /// PNG decoded from the data URI.
    pub favicon_png: Option<Vec<u8>>,
    pub enforces_secure_chat: Option<bool>,
    pub latency: Option<Duration>,
    pub legacy: bool,
    /// Host/port actually contacted (after SRV).
    pub resolved: (String, u16),
}

impl ServerStatus {
    /// MOTD as plain text (no `§` codes or component formatting).
    pub fn motd_plain(&self) -> String {
        strip_section_codes(&component_text(&self.description))
    }
}

fn component_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(component_text).collect(),
        Value::Object(o) => {
            let mut s = o.get("text").and_then(Value::as_str).unwrap_or_default().to_owned();
            if let Some(extra) = o.get("extra") {
                s.push_str(&component_text(extra));
            }
            s
        }
        _ => String::new(),
    }
}

fn strip_section_codes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// Pings the server: SRV (when no port) → modern → legacy, all within `timeout`.
pub async fn ping(address: &str, srv: &dyn SrvResolver, timeout: Duration) -> Result<ServerStatus> {
    tokio::time::timeout(timeout, ping_inner(address, srv)).await.map_err(|_| InstanceError::Timeout)?
}

async fn ping_inner(address: &str, srv: &dyn SrvResolver) -> Result<ServerStatus> {
    let addr = ServerAddress::parse(address)?;
    let (host, port) = match addr.port {
        Some(p) => (addr.host.clone(), p),
        None => srv.resolve(&addr.host).await.unwrap_or((addr.host.clone(), DEFAULT_PORT)),
    };
    match ping_modern(&host, port).await {
        Ok(s) => Ok(s),
        Err(modern_err) => {
            tracing::debug!(error = %modern_err, "modern ping failed; trying legacy");
            ping_legacy(&host, port).await.map_err(|_| modern_err)
        }
    }
}

fn perr(e: impl std::fmt::Display) -> InstanceError {
    InstanceError::Ping(e.to_string())
}

fn write_varint(out: &mut Vec<u8>, value: i32) {
    let mut v = value as u32;
    loop {
        if v & !0x7F == 0 {
            out.push(v as u8);
            return;
        }
        out.push((v as u8 & 0x7F) | 0x80);
        v >>= 7;
    }
}

async fn read_varint(s: &mut TcpStream) -> Result<i32> {
    let mut result = 0u32;
    for i in 0..5 {
        let b = s.read_u8().await.map_err(perr)?;
        result |= u32::from(b & 0x7F) << (7 * i);
        if b & 0x80 == 0 {
            return Ok(result as i32);
        }
    }
    Err(perr("VarInt too long"))
}

fn packet(id: i32, body: &[u8]) -> Vec<u8> {
    let mut inner = Vec::with_capacity(body.len() + 5);
    write_varint(&mut inner, id);
    inner.extend_from_slice(body);
    let mut out = Vec::with_capacity(inner.len() + 5);
    write_varint(&mut out, inner.len() as i32);
    out.extend_from_slice(&inner);
    out
}

async fn read_packet(s: &mut TcpStream) -> Result<(i32, Vec<u8>)> {
    let len = read_varint(s).await?;
    let len = usize::try_from(len).map_err(perr)?;
    if len == 0 || len > MAX_PACKET {
        return Err(perr(format!("invalid packet length: {len}")));
    }
    let mut buf = vec![0u8; len];
    s.read_exact(&mut buf).await.map_err(perr)?;
    // the id is a VarInt at the start of the body
    let mut id = 0u32;
    let mut pos = 0;
    loop {
        let b = *buf.get(pos).ok_or_else(|| perr("truncated packet"))?;
        id |= u32::from(b & 0x7F) << (7 * pos);
        pos += 1;
        if b & 0x80 == 0 {
            break;
        }
        if pos >= 5 {
            return Err(perr("VarInt too long"));
        }
    }
    Ok((id as i32, buf.split_off(pos)))
}

fn read_varint_slice(b: &[u8]) -> Result<(i32, usize)> {
    let mut v = 0u32;
    for (i, byte) in b.iter().take(5).enumerate() {
        v |= u32::from(byte & 0x7F) << (7 * i);
        if byte & 0x80 == 0 {
            return Ok((v as i32, i + 1));
        }
    }
    Err(perr("invalid VarInt"))
}

pub async fn ping_modern(host: &str, port: u16) -> Result<ServerStatus> {
    let mut s = TcpStream::connect((host, port)).await.map_err(perr)?;
    let _ = s.set_nodelay(true);
    let mut hs = Vec::new();
    write_varint(&mut hs, -1);
    write_varint(&mut hs, host.len() as i32);
    hs.extend_from_slice(host.as_bytes());
    hs.extend_from_slice(&port.to_be_bytes());
    write_varint(&mut hs, 1);
    let mut out = packet(0x00, &hs);
    out.extend(packet(0x00, &[]));
    s.write_all(&out).await.map_err(perr)?;

    let (id, body) = read_packet(&mut s).await?;
    if id != 0x00 {
        return Err(perr(format!("unexpected packet {id}")));
    }
    let (slen, off) = read_varint_slice(&body)?;
    let slen = usize::try_from(slen).map_err(perr)?;
    let json = body.get(off..off + slen).ok_or_else(|| perr("truncated string"))?;
    let v: Value = serde_json::from_slice(json).map_err(perr)?;

    let mut status = parse_status_json(&v, host, port);
    // Ping/pong for latency (a failure here does not invalidate the status).
    let token: i64 = 0x4865_726d_6573;
    let started = Instant::now();
    if s.write_all(&packet(0x01, &token.to_be_bytes())).await.is_ok()
        && let Ok((0x01, pong)) = read_packet(&mut s).await
        && pong.as_slice() == token.to_be_bytes()
    {
        status.latency = Some(started.elapsed());
    }
    Ok(status)
}

fn parse_status_json(v: &Value, host: &str, port: u16) -> ServerStatus {
    let version = v.get("version");
    let players = v.get("players");
    let favicon_png = v
        .get("favicon")
        .and_then(Value::as_str)
        .and_then(|f| f.split_once("base64,").map(|(_, d)| d))
        .and_then(|d| base64::engine::general_purpose::STANDARD.decode(d.replace(['\n', '\r'], "")).ok());
    ServerStatus {
        version_name: version.and_then(|x| x.get("name")).and_then(Value::as_str).unwrap_or_default().to_owned(),
        protocol: version.and_then(|x| x.get("protocol")).and_then(Value::as_i64).unwrap_or(-1) as i32,
        players_online: players.and_then(|p| p.get("online")).and_then(Value::as_i64).unwrap_or(0),
        players_max: players.and_then(|p| p.get("max")).and_then(Value::as_i64).unwrap_or(0),
        player_sample: players
            .and_then(|p| p.get("sample"))
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.get("name")?.as_str().map(str::to_owned)).collect())
            .unwrap_or_default(),
        description: v.get("description").cloned().unwrap_or(Value::Null),
        favicon_png,
        enforces_secure_chat: v.get("enforcesSecureChat").and_then(Value::as_bool),
        latency: None,
        legacy: false,
        resolved: (host.to_owned(), port),
    }
}

fn utf16be(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

/// Legacy ping: `FE 01` + `FA MC|PingHost` (works with 1.4–1.6; beta servers also accept it and
/// answer `MOTD§online§max`).
pub async fn ping_legacy(host: &str, port: u16) -> Result<ServerStatus> {
    let mut s = TcpStream::connect((host, port)).await.map_err(perr)?;
    let started = Instant::now();
    let mut req = vec![0xFE, 0x01, 0xFA];
    let channel = "MC|PingHost";
    req.extend_from_slice(&(channel.encode_utf16().count() as u16).to_be_bytes());
    req.extend(utf16be(channel));
    let host16 = utf16be(host);
    let data_len = 1 + 2 + host16.len() + 4;
    req.extend_from_slice(&(data_len as u16).to_be_bytes());
    req.push(74); // protocol of 1.6.2
    req.extend_from_slice(&((host16.len() / 2) as u16).to_be_bytes());
    req.extend(host16);
    req.extend_from_slice(&i32::from(port).to_be_bytes());
    s.write_all(&req).await.map_err(perr)?;

    let kind = s.read_u8().await.map_err(perr)?;
    if kind != 0xFF {
        return Err(perr(format!("unexpected legacy response: {kind:#x}")));
    }
    let chars = s.read_u16().await.map_err(perr)? as usize;
    let mut buf = vec![0u8; chars * 2];
    s.read_exact(&mut buf).await.map_err(perr)?;
    let latency = started.elapsed();
    let units: Vec<u16> = buf.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
    let text = String::from_utf16_lossy(&units);
    let mut st = parse_legacy(&text).ok_or_else(|| perr("malformed legacy response"))?;
    st.latency = Some(latency);
    st.resolved = (host.to_owned(), port);
    Ok(st)
}

fn parse_legacy(text: &str) -> Option<ServerStatus> {
    let base = |motd: &str, online: &str, max: &str, protocol: i32, version: &str| ServerStatus {
        version_name: version.to_owned(),
        protocol,
        players_online: online.trim().parse().unwrap_or(0),
        players_max: max.trim().parse().unwrap_or(0),
        player_sample: Vec::new(),
        description: Value::String(motd.to_owned()),
        favicon_png: None,
        enforces_secure_chat: None,
        latency: None,
        legacy: true,
        resolved: (String::new(), 0),
    };
    if let Some(rest) = text.strip_prefix("§1\0") {
        let parts: Vec<&str> = rest.split('\0').collect();
        if parts.len() < 5 {
            return None;
        }
        return Some(base(parts[2], parts[3], parts[4], parts[0].parse().unwrap_or(-1), parts[1]));
    }
    let mut parts = text.rsplitn(3, '§');
    let max = parts.next()?;
    let online = parts.next()?;
    let motd = parts.next()?;
    Some(base(motd, online, max, -1, ""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn address_parsing() {
        assert_eq!(ServerAddress::parse("mc.x.com").unwrap(), ServerAddress { host: "mc.x.com".into(), port: None });
        assert_eq!(ServerAddress::parse("mc.x.com:25570").unwrap().port, Some(25570));
        assert_eq!(ServerAddress::parse("[::1]:1").unwrap(), ServerAddress { host: "::1".into(), port: Some(1) });
        assert!(ServerAddress::parse("a:b").is_err());
    }

    #[test]
    fn varint_encoding() {
        let mut v = Vec::new();
        write_varint(&mut v, -1);
        assert_eq!(v, [0xFF, 0xFF, 0xFF, 0xFF, 0x0F]);
        assert_eq!(read_varint_slice(&v).unwrap(), (-1, 5));
        let mut v = Vec::new();
        write_varint(&mut v, 300);
        assert_eq!(v, [0xAC, 0x02]);
    }

    #[test]
    fn legacy_formats() {
        let s = parse_legacy("§1\x00127\x001.6.4\x00A §aMOTD\x005\x0020").unwrap();
        assert_eq!((s.protocol, s.players_online, s.players_max), (127, 5, 20));
        assert_eq!(s.version_name, "1.6.4");
        let b = parse_legacy("Old§3§10").unwrap();
        assert_eq!(b.players_max, 10);
        assert_eq!(b.motd_plain(), "Old");
    }

    async fn fake_modern(listener: TcpListener) {
        let (mut s, _) = listener.accept().await.unwrap();
        let (id, body) = read_packet(&mut s).await.unwrap();
        assert_eq!(id, 0);
        assert_eq!(read_varint_slice(&body).unwrap().0, -1);
        let (id, _) = read_packet(&mut s).await.unwrap();
        assert_eq!(id, 0);
        let json = r#"{"version":{"name":"1.21.1","protocol":767},"players":{"max":100,"online":3,"sample":[{"name":"Steve","id":"x"}]},"description":{"text":"Hello ","extra":[{"text":"§cworld"}]},"favicon":"data:image/png;base64,iVBORw0KGgo="}"#;
        let mut body = Vec::new();
        write_varint(&mut body, json.len() as i32);
        body.extend_from_slice(json.as_bytes());
        s.write_all(&packet(0, &body)).await.unwrap();
        let (id, pong) = read_packet(&mut s).await.unwrap();
        assert_eq!(id, 1);
        s.write_all(&packet(1, &pong)).await.unwrap();
    }

    #[tokio::test]
    async fn modern_ping_against_fake_server() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let server = tokio::spawn(fake_modern(l));
        let st = ping(&format!("127.0.0.1:{port}"), &NoSrv, DEFAULT_TIMEOUT).await.unwrap();
        server.await.unwrap();
        assert_eq!(st.protocol, 767);
        assert_eq!(st.players_online, 3);
        assert_eq!(st.player_sample, vec!["Steve"]);
        assert_eq!(st.motd_plain(), "Hello world");
        assert!(st.latency.is_some());
        assert_eq!(&st.favicon_png.unwrap()[1..4], b"PNG");
        assert!(!st.legacy);
    }

    #[tokio::test]
    async fn legacy_fallback_against_fake_server() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            // 1st connection: modern attempt -> close without answering
            let (mut s, _) = l.accept().await.unwrap();
            let mut b = [0u8; 64];
            let _ = s.read(&mut b).await;
            drop(s);
            // 2nd connection: FE 01
            let (mut s, _) = l.accept().await.unwrap();
            let mut first = [0u8; 2];
            s.read_exact(&mut first).await.unwrap();
            assert_eq!(first, [0xFE, 0x01]);
            let msg = utf16be("§1\x0078\x001.6.4\x00Old server\x002\x0010");
            let mut out = vec![0xFF];
            out.extend_from_slice(&((msg.len() / 2) as u16).to_be_bytes());
            out.extend(msg);
            s.write_all(&out).await.unwrap();
            // Drain the rest of the request and wait for the client to close (closing with
            // unread data would send RST on some platforms).
            let mut rest = [0u8; 256];
            while matches!(s.read(&mut rest).await, Ok(n) if n > 0) {}
        });
        let st = ping(&format!("127.0.0.1:{port}"), &NoSrv, DEFAULT_TIMEOUT).await.unwrap();
        server.await.unwrap();
        assert!(st.legacy);
        assert_eq!(st.protocol, 78);
        assert_eq!(st.motd_plain(), "Old server");
    }

    struct FakeSrv(u16);
    #[async_trait::async_trait]
    impl SrvResolver for FakeSrv {
        async fn resolve(&self, _host: &str) -> Option<(String, u16)> {
            Some(("127.0.0.1".into(), self.0))
        }
    }

    #[tokio::test]
    async fn srv_redirect_and_timeout() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let server = tokio::spawn(fake_modern(l));
        let st = ping("my.server.invalid", &FakeSrv(port), DEFAULT_TIMEOUT).await.unwrap();
        server.await.unwrap();
        assert_eq!(st.resolved, ("127.0.0.1".into(), port));

        // server that accepts and never answers
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let _hold = tokio::spawn(async move {
            let mut conns = Vec::new();
            while let Ok((s, _)) = l.accept().await {
                conns.push(s);
            }
        });
        let r = ping(&format!("127.0.0.1:{port}"), &NoSrv, Duration::from_millis(300)).await;
        assert!(matches!(r, Err(InstanceError::Timeout)));
    }
}
