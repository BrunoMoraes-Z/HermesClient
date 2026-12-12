//! Byte forwarding between a TCP socket and a QUIC stream pair.

use iroh::endpoint::{RecvStream, SendStream};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

/// Copies both directions until both are done or either fails. Ends the QUIC send side
/// cleanly (or resets it after an error) and shuts the TCP write side down.
pub(crate) async fn splice(tcp: TcpStream, mut send: SendStream, mut recv: RecvStream) {
    let _ = tcp.set_nodelay(true);
    let (mut tcp_read, mut tcp_write) = tcp.into_split();
    let up = async {
        let r = tokio::io::copy(&mut tcp_read, &mut send).await;
        match r {
            Ok(_) => {
                let _ = send.finish();
            }
            Err(_) => {
                let _ = send.reset(0u32.into());
            }
        }
        r.is_ok()
    };
    let down = async {
        let r = tokio::io::copy(&mut recv, &mut tcp_write).await;
        let _ = tcp_write.shutdown().await;
        if r.is_err() {
            let _ = recv.stop(0u32.into());
        }
        r.is_ok()
    };
    // A half-closed direction is normal (the game closed its side); a failed one means the
    // connection is broken: stop waiting for the other direction then.
    tokio::pin!(up, down);
    let (mut up_done, mut down_done) = (false, false);
    while !(up_done && down_done) {
        tokio::select! {
            ok = &mut up, if !up_done => {
                up_done = true;
                if !ok { break; }
            }
            ok = &mut down, if !down_done => {
                down_done = true;
                if !ok { break; }
            }
        }
    }
}
