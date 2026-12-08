use tokio::io::{AsyncRead, AsyncReadExt};

use super::RconError;

pub(crate) const TYPE_RESPONSE: i32 = 0;
pub(crate) const TYPE_COMMAND: i32 = 2;
pub(crate) const TYPE_AUTH_RESPONSE: i32 = 2;
pub(crate) const TYPE_AUTH: i32 = 3;

/// `id` + `type` + two NUL terminators.
pub(crate) const HEADER_AND_TERMINATORS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Packet {
    pub id: i32,
    pub kind: i32,
    pub body: Vec<u8>,
}

/// Encodes a packet. The caller guarantees `body` is small (validated against the configured limit).
pub(crate) fn encode(id: i32, kind: i32, body: &[u8]) -> Vec<u8> {
    let len = i32::try_from(body.len() + HEADER_AND_TERMINATORS).unwrap_or(i32::MAX);
    let mut out = Vec::with_capacity(body.len() + 14);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(body);
    out.extend_from_slice(&[0, 0]);
    out
}

/// Reads one packet. `max_len` bounds the length field (untrusted input).
pub(crate) async fn read_packet<R: AsyncRead + Unpin>(r: &mut R, max_len: usize) -> Result<Packet, RconError> {
    let mut len_buf = [0u8; 4];
    match r.read_exact(&mut len_buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Err(RconError::Disconnected),
        Err(e) => return Err(e.into()),
    }
    let len = i32::from_le_bytes(len_buf);
    let len = usize::try_from(len).map_err(|_| RconError::Protocol(format!("negative packet length {len}")))?;
    if len < HEADER_AND_TERMINATORS || len > max_len {
        return Err(RconError::Protocol(format!("packet length {len} out of range")));
    }
    let mut buf = vec![0u8; len];
    match r.read_exact(&mut buf).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Err(RconError::Disconnected),
        Err(e) => return Err(e.into()),
    }
    let id = i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
    let kind = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    let mut body = buf.split_off(8);
    // Body is NUL-terminated, followed by an empty NUL-terminated string. Be lenient about the
    // exact number of terminators some servers send.
    while body.last() == Some(&0) {
        body.pop();
    }
    Ok(Packet { id, kind, body })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn roundtrip_and_limits() {
        let bytes = encode(7, TYPE_COMMAND, b"list");
        assert_eq!(&bytes[..4], &14i32.to_le_bytes());
        let p = read_packet(&mut bytes.as_slice(), 4096).await.unwrap();
        assert_eq!(p, Packet { id: 7, kind: TYPE_COMMAND, body: b"list".to_vec() });

        let mut big = encode(1, 0, &[b'a'; 100]);
        assert!(matches!(read_packet(&mut big.as_slice(), 50).await, Err(RconError::Protocol(_))));
        big[..4].copy_from_slice(&(-5i32).to_le_bytes());
        assert!(matches!(read_packet(&mut big.as_slice(), 4096).await, Err(RconError::Protocol(_))));
        let truncated = &encode(1, 0, b"abc")[..8];
        assert!(matches!(read_packet(&mut &truncated[..], 4096).await, Err(RconError::Disconnected)));
    }
}
