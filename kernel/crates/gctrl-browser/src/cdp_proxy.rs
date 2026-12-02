//! WebSocket proxy: client ⇆ kernel ⇆ Chromium.
//!
//! The kernel relays text/binary frames bidirectionally and taps each text
//! frame into a `broadcast` channel that the recorder subscribes to. Client
//! commands pass [`screen_client_frame`] first; a refused command gets a
//! CDP error response and never reaches Chromium. The broadcast channel
//! is bounded; when the recorder lags, oldest frames are dropped via
//! tokio's built-in `RecvError::Lagged`.

use axum::extract::ws::{Message as AxumMsg, WebSocket};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tracing::{debug, warn};

use crate::error::BrowserError;
use crate::guard::screen_client_frame;

/// One CDP message as it crosses the proxy. `direction` lets the recorder
/// distinguish client→browser commands from browser→client events.
#[derive(Debug, Clone)]
pub struct CdpFrame {
    pub direction: FrameDirection,
    /// JSON text payload. Binary CDP frames are not fanned out (rare in
    /// CDP — usually screenshots when explicitly enabled, fetched via
    /// dedicated routes by the recorder).
    pub payload: String,
    pub ts: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDirection {
    ClientToBrowser,
    BrowserToClient,
}

/// Capacity of the per-session frame broadcast channel.
pub const FRAME_TAP_CAPACITY: usize = 1024;

/// Run the bidirectional proxy until either side closes. Tap each text
/// frame onto `tap`. The proxy never blocks on `tap.send` — broadcast
/// channels drop oldest frames automatically when full and surface that
/// to subscribers via `RecvError::Lagged`.
pub async fn run_proxy(
    client: WebSocket,
    upstream_url: String,
    tap: broadcast::Sender<CdpFrame>,
) -> Result<(), BrowserError> {
    let (upstream_ws, _) = tokio_tungstenite::connect_async(&upstream_url)
        .await
        .map_err(|e| BrowserError::Cdp(format!("connect upstream: {e}")))?;

    let (mut client_tx, mut client_rx) = client.split();
    let (mut up_tx, mut up_rx) = upstream_ws.split();

    loop {
        tokio::select! {
            // Client → Browser
            msg = client_rx.next() => match msg {
                Some(Ok(AxumMsg::Text(text))) => {
                    let s = text.to_string();
                    if let Some(reply) = screen_client_frame(&s) {
                        debug!("proxy: refused a client command");
                        if !reply.is_empty() {
                            if let Err(e) = client_tx.send(AxumMsg::Text(reply.into())).await {
                                warn!(error=%e, "proxy: client send failed");
                                break;
                            }
                        }
                        continue;
                    }
                    if let Err(e) = up_tx.send(TungMsg::Text(s.clone().into())).await {
                        warn!(error=%e, "proxy: upstream send failed");
                        break;
                    }
                    let _ = tap.send(CdpFrame {
                        direction: FrameDirection::ClientToBrowser,
                        payload: s,
                        ts: chrono::Utc::now(),
                    });
                }
                Some(Ok(AxumMsg::Binary(bin))) => {
                    // A binary command passes the same screen as a text
                    // one; a payload that is not UTF-8 JSON (CBOR) cannot
                    // be screened and is dropped.
                    let screened = match std::str::from_utf8(&bin) {
                        Ok(s) => screen_client_frame(s),
                        Err(_) => Some(String::new()),
                    };
                    if let Some(reply) = screened {
                        debug!("proxy: refused a binary client frame");
                        if !reply.is_empty() {
                            if let Err(e) = client_tx.send(AxumMsg::Text(reply.into())).await {
                                warn!(error=%e, "proxy: client send failed");
                                break;
                            }
                        }
                        continue;
                    }
                    if let Err(e) = up_tx.send(TungMsg::Binary(bin.into())).await {
                        warn!(error=%e, "proxy: upstream send failed");
                        break;
                    }
                }
                Some(Ok(AxumMsg::Ping(p))) => {
                    let _ = up_tx.send(TungMsg::Ping(p.into())).await;
                }
                Some(Ok(AxumMsg::Pong(_))) => {}
                Some(Ok(AxumMsg::Close(_))) | None => {
                    debug!("proxy: client closed");
                    let _ = up_tx.send(TungMsg::Close(None)).await;
                    break;
                }
                Some(Err(e)) => {
                    warn!(error=%e, "proxy: client recv error");
                    break;
                }
            },
            // Browser → Client
            msg = up_rx.next() => match msg {
                Some(Ok(TungMsg::Text(text))) => {
                    let s = text.to_string();
                    if let Err(e) = client_tx.send(AxumMsg::Text(s.clone().into())).await {
                        warn!(error=%e, "proxy: client send failed");
                        break;
                    }
                    let _ = tap.send(CdpFrame {
                        direction: FrameDirection::BrowserToClient,
                        payload: s,
                        ts: chrono::Utc::now(),
                    });
                }
                Some(Ok(TungMsg::Binary(bin))) => {
                    if let Err(e) = client_tx.send(AxumMsg::Binary(bin.into())).await {
                        warn!(error=%e, "proxy: client send failed");
                        break;
                    }
                }
                Some(Ok(TungMsg::Ping(p))) => {
                    let _ = client_tx.send(AxumMsg::Ping(p.into())).await;
                }
                Some(Ok(TungMsg::Pong(_))) | Some(Ok(TungMsg::Frame(_))) => {}
                Some(Ok(TungMsg::Close(_))) | None => {
                    debug!("proxy: upstream closed");
                    let _ = client_tx.send(AxumMsg::Close(None)).await;
                    break;
                }
                Some(Err(e)) => {
                    warn!(error=%e, "proxy: upstream recv error");
                    break;
                }
            },
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_direction_compiles() {
        let _ = FrameDirection::ClientToBrowser;
        assert_eq!(FRAME_TAP_CAPACITY, 1024);
    }

    async fn next_json<S>(ws: &mut S) -> serde_json::Value
    where
        S: StreamExt<Item = Result<TungMsg, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        loop {
            if let Some(Ok(TungMsg::Text(t))) = ws.next().await {
                return serde_json::from_str(&t).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn refused_commands_never_reach_chromium() {
        use axum::extract::ws::WebSocketUpgrade;
        use serde_json::json;

        // Stand-in Chromium: records every command and answers it.
        let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_url = format!("ws://{}/devtools/browser/x", upstream.local_addr().unwrap());
        let (seen_tx, mut seen_rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
        tokio::spawn(async move {
            let (stream, _) = upstream.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            while let Some(Ok(TungMsg::Text(t))) = ws.next().await {
                let cmd: serde_json::Value = serde_json::from_str(&t).unwrap();
                let reply = json!({"id": cmd["id"], "result": {}}).to_string();
                seen_tx.send(cmd).unwrap();
                ws.send(TungMsg::Text(reply)).await.unwrap();
            }
        });

        let (tap, _) = broadcast::channel(16);
        let app = axum::Router::new().route(
            "/cdp",
            axum::routing::get(move |ws: WebSocketUpgrade| {
                let (url, tap) = (upstream_url.clone(), tap.clone());
                async move {
                    ws.on_upgrade(move |socket| async move {
                        let _ = run_proxy(socket, url, tap).await;
                    })
                }
            }),
        );
        let kernel = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = kernel.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(kernel, app).await.unwrap() });

        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/cdp"))
            .await
            .unwrap();
        let send = |v: serde_json::Value| TungMsg::Text(v.to_string());
        client
            .send(send(
                json!({"id": 1, "sessionId": "S", "method": "Page.navigate",
                "params": {"url": "file:///etc/passwd"}}),
            ))
            .await
            .unwrap();
        let refused = next_json(&mut client).await;
        assert_eq!(refused["id"], 1);
        assert_eq!(refused["sessionId"], "S");
        assert!(refused["error"]["message"].is_string());

        client
            .send(TungMsg::Binary(
                json!({"id": 2, "method": "DOM.setFileInputFiles", "params": {"files": ["/etc/hosts"]}})
                    .to_string()
                    .into_bytes(),
            ))
            .await
            .unwrap();
        assert_eq!(next_json(&mut client).await["id"], 2);

        client
            .send(send(json!({"id": 3, "method": "Page.navigate",
                "params": {"url": "https://example.com/"}})))
            .await
            .unwrap();
        let passed = next_json(&mut client).await;
        assert_eq!(passed["id"], 3);
        assert!(passed.get("error").is_none());

        // Chromium saw only the allowed command.
        assert_eq!(seen_rx.recv().await.unwrap()["id"], 3);
        assert!(seen_rx.try_recv().is_err());
    }
}
