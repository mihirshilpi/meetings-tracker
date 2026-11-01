//! WebSocket plumbing shared by the online/offline engines and the server warm-up.

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::protocol::{DONE, DONE_ACK, SherpaResult, encode_f32_le, encode_offline_request};
use crate::constants::WS_CONNECT_TIMEOUT_MS;
use crate::{Error, Result};

/// A client connection to a sherpa server.
pub(crate) type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// `connect_async` bounded by `WS_CONNECT_TIMEOUT_MS`.
pub(crate) async fn connect(url: &str) -> Result<WsStream> {
    let fut = tokio_tungstenite::connect_async(url);
    match tokio::time::timeout(Duration::from_millis(WS_CONNECT_TIMEOUT_MS), fut).await {
        Ok(Ok((ws, _resp))) => Ok(ws),
        Ok(Err(e)) => Err(Error::WebSocket(format!("connect {url}: {e}"))),
        Err(_) => Err(Error::WebSocket(format!(
            "connect {url}: timed out after {WS_CONNECT_TIMEOUT_MS} ms"
        ))),
    }
}

/// Online warm-up: 1 s of zeros through a full stream + `Done`, until `Done!` or close.
pub(crate) async fn warm_up_online(url: &str) -> Result<()> {
    let mut ws = connect(url).await?;
    ws.send(Message::Binary(encode_f32_le(&[0i16; 16_000])))
        .await
        .map_err(ws_err)?;
    ws.send(Message::text(DONE)).await.map_err(ws_err)?;
    while let Some(msg) = ws.next().await {
        match msg.map_err(ws_err)? {
            Message::Text(t) if t.as_str().trim() == DONE_ACK => break,
            Message::Close(_) => return Ok(()),
            _ => {}
        }
    }
    let _ = ws.close(None).await;
    Ok(())
}

/// One offline request: send the framed utterance, read exactly one JSON text reply, send `Done`, close.
///
/// "The offline server always sends one result message (even for silence), so closing without one means the server
/// died" (reference note 4.5): that is an `Error::WebSocket`.
pub(crate) async fn offline_request(
    url: &str,
    samples: &[i16],
    reply_timeout: Duration,
) -> Result<SherpaResult> {
    let mut ws = connect(url).await?;
    for frame in encode_offline_request(samples) {
        ws.send(Message::Binary(frame)).await.map_err(ws_err)?;
    }
    let read = async {
        while let Some(msg) = ws.next().await {
            match msg.map_err(ws_err)? {
                Message::Text(t) => {
                    return Ok(SherpaResult::parse(t.as_str(), 0).unwrap_or_default());
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        Err(Error::WebSocket(
            "offline server closed without a result".into(),
        ))
    };
    let res = match tokio::time::timeout(reply_timeout, read).await {
        Ok(r) => r,
        Err(_) => Err(Error::WebSocket(format!(
            "offline server sent no result within {} ms",
            reply_timeout.as_millis()
        ))),
    };
    if res.is_ok() {
        let _ = ws.send(Message::text(DONE)).await;
    }
    let _ = ws.close(None).await;
    res
}

pub(crate) fn ws_err(e: tokio_tungstenite::tungstenite::Error) -> Error {
    Error::WebSocket(e.to_string())
}
