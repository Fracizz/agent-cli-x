//! WebSocket transport for a hosted Hub. The relay carries the existing peer TLS byte stream.

use super::{HubConfig, CONNECT_TIMEOUT, REPLY_TIMEOUT};
use crate::error::{AppError, Result};
use crate::{tls, util};
use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::ServerName;
use serde_json::{json, Value};
use std::io;
use std::net::{TcpListener, TcpStream};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Runtime;
use tokio::time::{interval, sleep_until, timeout, Instant};
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest, http::Uri, protocol::WebSocketConfig, Error, Message,
};
use tokio_tungstenite::WebSocketStream;

type WebSocket = WebSocketStream<TlsStream<tokio::net::TcpStream>>;

const HEARTBEAT: Duration = Duration::from_secs(5);
const FRAME_SIZE: usize = 32 * 1024;
const SOCKET_LIMIT: usize = 64 * 1024;

pub fn is_url(addr: &str) -> bool {
    addr.starts_with("wss://")
}

pub fn validate_url(addr: &str) -> Result<String> {
    let addr = addr.trim();
    let invalid = || AppError::bad_request("use wss://host[:port] without credentials or a path");
    let uri: Uri = addr.parse().map_err(|_| invalid())?;
    let authority = uri.authority().ok_or_else(invalid)?;
    if !is_url(addr)
        || addr.contains(['#', '?', '\\'])
        || authority.as_str().contains('@')
        || authority.host().is_empty()
        || (authority.as_str() != authority.host() && authority.port_u16().is_none())
        || authority.port_u16() == Some(0)
        || uri.path() != "/"
        || addr.len() > 512
    {
        return Err(invalid());
    }
    Ok(addr.trim_end_matches('/').to_owned())
}

fn runtime() -> Result<&'static Runtime> {
    static RUNTIME: OnceLock<io::Result<Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .thread_name("hub-websocket")
                .build()
        })
        .as_ref()
        .map_err(|e| AppError::io(format!("start Hub WebSocket runtime: {e}")))
}

fn socket_error(error: Error) -> AppError {
    if matches!(&error, Error::Http(reply) if reply.status().as_u16() == 401) {
        return AppError::auth("wrong Hub join key; get the current invitation");
    }
    if matches!(&error, Error::Http(reply) if reply.status().as_u16() == 503) {
        return AppError::new("busy", "Hub is busy");
    }
    AppError::connect(format!("Hub WebSocket: {error}"))
}

async fn open(cfg: &HubConfig, path: &str) -> Result<WebSocket> {
    let addr = validate_url(&cfg.addr)?;
    let mut request = format!("{addr}{path}")
        .into_client_request()
        .map_err(socket_error)?;
    let uri = request.uri();
    let host = uri.host().expect("validated WebSocket URL");
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = uri.port_u16().unwrap_or(443);
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| AppError::bad_request("invalid Hub hostname"))?;
    let tcp = tokio::net::TcpStream::connect((host, port))
        .await
        .map_err(|e| AppError::connect(format!("Hub {addr}: {e}")))?;
    tcp.set_nodelay(true)?;
    let connector = tokio_rustls::TlsConnector::from(tls::origin_config()?);
    let stream = connector
        .connect(name, tcp)
        .await
        .map_err(|e| AppError::connect(format!("Hub {addr} TLS verification: {e}")))?;
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", cfg.key)
            .parse()
            .map_err(|_| AppError::bad_request("invalid Hub join key"))?,
    );
    let limits = WebSocketConfig::default()
        .max_message_size(Some(SOCKET_LIMIT))
        .max_frame_size(Some(SOCKET_LIMIT))
        .max_write_buffer_size(256 * 1024);
    let (socket, _) = tokio_tungstenite::client_async_with_config(request, stream, Some(limits))
        .await
        .map_err(socket_error)?;
    Ok(socket)
}

async fn read_text(socket: &mut WebSocket) -> Result<String> {
    loop {
        match socket.next().await.transpose().map_err(socket_error)? {
            Some(Message::Text(text)) => return Ok(text.to_string()),
            Some(Message::Ping(_) | Message::Pong(_)) => {}
            Some(Message::Close(_)) | None => {
                return Err(AppError::connect("Hub WebSocket closed"));
            }
            _ => return Err(AppError::connect("invalid Hub WebSocket message")),
        }
    }
}

async fn send_text(socket: &mut WebSocket, text: String) -> Result<()> {
    socket.send(Message::text(text)).await.map_err(socket_error)
}

fn timed_out() -> AppError {
    AppError::new("timeout", "timed out waiting for the Hub WebSocket")
}

async fn session(
    cfg: &HubConfig,
    path: &str,
    body: &Value,
    identity: Option<tls::Identity>,
) -> Result<(WebSocket, Value)> {
    let mut socket = timeout(CONNECT_TIMEOUT + REPLY_TIMEOUT, open(cfg, path))
        .await
        .map_err(|_| timed_out())??;
    let handshake = async {
        let request = match identity {
            Some(identity) => {
                let challenge = read_text(&mut socket).await?;
                if !is_nonce(&challenge) {
                    return Err(AppError::connect("invalid Hub identity challenge"));
                }
                let proof = format!("agent-cli-x hub websocket v1\n{path}\n{challenge}");
                let (cert, proof) = identity.sign_hub_challenge(proof.as_bytes())?;
                json!({"body": body, "certificate": util::hex(cert), "proof": util::hex(&proof)})
            }
            None => json!({"body": body}),
        };
        send_text(&mut socket, request.to_string()).await?;
        let reply = read_text(&mut socket).await?;
        let envelope: Value = serde_json::from_str(&reply)
            .map_err(|e| AppError::connect(format!("invalid Hub WebSocket reply: {e}")))?;
        if let Some(body) = envelope.get("body") {
            return Ok(body.clone());
        }
        Err(crate::http::remote_error(
            &envelope,
            envelope["status"]
                .as_u64()
                .and_then(|s| u16::try_from(s).ok())
                .unwrap_or(502),
        ))
    };
    let wait = if path == "/v1/hub/dial" {
        super::relay::CLAIM + REPLY_TIMEOUT
    } else {
        REPLY_TIMEOUT
    };
    let response = timeout(wait, handshake).await.map_err(|_| timed_out())??;
    Ok((socket, response))
}

fn is_nonce(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn call(
    cfg: &HubConfig,
    path: &str,
    body: &Value,
    identity: Option<tls::Identity>,
) -> Result<Value> {
    let (_, response) = runtime()?.block_on(session(cfg, path, body, identity))?;
    Ok(response)
}

pub(super) fn listen(
    home: &std::path::Path,
    cfg: &HubConfig,
    incoming: &impl Fn(HubConfig, String),
) -> Result<()> {
    let identity = tls::identity(home)?;
    runtime()?.block_on(async {
        let (mut socket, _) = session(cfg, "/v1/hub/listen", &json!({}), Some(identity)).await?;
        crate::slog!("hub {}: relay connected", cfg.addr);
        let mut heartbeat = interval(HEARTBEAT);
        let mut last_pong = Instant::now();
        loop {
            tokio::select! {
                _ = heartbeat.tick() => {
                    if super::load(home)?.as_ref() != Some(cfg) {
                        break;
                    }
                    if last_pong.elapsed() >= HEARTBEAT * 3 {
                        return Err(timed_out());
                    }
                    timeout(REPLY_TIMEOUT, send_text(&mut socket, "ping".into()))
                        .await.map_err(|_| timed_out())??;
                }
                text = read_text(&mut socket) => {
                    let text = text?;
                    if text == "pong" {
                        last_pong = Instant::now();
                    } else if is_nonce(&text) {
                        if super::load(home)?.as_ref() != Some(cfg) {
                            break;
                        }
                        incoming(cfg.clone(), text);
                    } else {
                        return Err(AppError::connect("invalid Hub relay ticket"));
                    }
                }
            }
        }
        let _ = timeout(REPLY_TIMEOUT, socket.close(None)).await;
        Ok(())
    })
}

pub(super) fn relay(
    cfg: &HubConfig,
    path: &str,
    body: &Value,
    identity: Option<tls::Identity>,
) -> Result<(TcpStream, String)> {
    let runtime = runtime()?;
    let (socket, _) = runtime.block_on(session(cfg, path, body, identity))?;
    let source = socket
        .get_ref()
        .get_ref()
        .0
        .peer_addr()
        .map(|addr| addr.ip().to_string())
        .unwrap_or_default();
    let (app, bridge) = loopback_pair()?;
    bridge.set_nonblocking(true)?;
    runtime.spawn(async move {
        if let Ok(bridge) = tokio::net::TcpStream::from_std(bridge) {
            let _ = pump(socket, bridge).await;
        }
    });
    Ok((app, source))
}

// Use the existing TCP peer TLS, timeouts and half-close handling over a private local socket pair.
fn loopback_pair() -> io::Result<(TcpStream, TcpStream)> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let addr = listener.local_addr()?;
    let app = TcpStream::connect(addr)?;
    let (bridge, peer) = listener.accept()?;
    if peer != app.local_addr()? {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            "unexpected Hub relay socket",
        ));
    }
    app.set_nodelay(true)?;
    bridge.set_nodelay(true)?;
    Ok((app, bridge))
}

async fn pump(socket: WebSocket, bridge: tokio::net::TcpStream) -> Result<()> {
    let (mut send, mut recv) = socket.split();
    let (mut from_peer, mut to_peer) = bridge.into_split();
    let last_data = Mutex::new(Instant::now());
    let touch = || *last_data.lock().unwrap() = Instant::now();
    let upload = async {
        let mut buf = vec![0; FRAME_SIZE];
        let mut heartbeat = interval(Duration::from_secs(25));
        loop {
            let message = tokio::select! {
                n = from_peer.read(&mut buf) => match n? {
                    0 => break,
                    n => {
                        touch();
                        Message::binary(buf[..n].to_vec())
                    },
                },
                _ = heartbeat.tick() => Message::text("ping"),
            };
            send.send(message).await.map_err(socket_error)?;
        }
        send.send(Message::text("fin")).await.map_err(socket_error)
    };
    let download = async {
        while let Some(message) = recv.next().await.transpose().map_err(socket_error)? {
            match message {
                Message::Binary(data) => {
                    touch();
                    to_peer.write_all(&data).await?;
                }
                Message::Text(text) if text == "fin" => break,
                Message::Text(text) if text == "pong" => {}
                Message::Ping(_) | Message::Pong(_) => {}
                Message::Close(_) => break,
                _ => return Err(AppError::connect("invalid Hub relay frame")),
            }
        }
        to_peer.shutdown().await?;
        Ok(())
    };
    let idle = async {
        loop {
            let deadline = *last_data.lock().unwrap() + super::relay::IDLE;
            sleep_until(deadline).await;
            if last_data.lock().unwrap().elapsed() >= super::relay::IDLE {
                return Err(timed_out());
            }
        }
    };
    tokio::select! {
        result = async { tokio::try_join!(upload, download).map(|_| ()) } => result,
        result = idle => result,
    }
}

#[cfg(test)]
mod tests {
    use super::validate_url;

    #[test]
    fn validates_websocket_hub_origin() {
        for (input, expected) in [
            ("wss://example.pages.dev/", "wss://example.pages.dev"),
            ("wss://hub.example:443", "wss://hub.example:443"),
            ("wss://[::1]:8443", "wss://[::1]:8443"),
        ] {
            assert_eq!(validate_url(input).unwrap(), expected);
        }
        for input in [
            "ws://hub.example",
            "wss://user@hub.example",
            "wss://hub.example/hub",
            "wss://hub.example/?key=foo",
            "wss://hub.example/#fragment",
            "wss://hub.example:0",
            "wss://hub.example:65536",
            "wss://hub.example:abc",
        ] {
            assert!(validate_url(input).is_err(), "accepted {input}");
        }
    }
}
