//! 单端口反向中继。listen 是带心跳的控制连接，每次 dial 分配一次性票据。
//! serve 用同一证书回连 accept。两侧确认切换后丢弃 Hub TLS 状态，
//! 在同一对 TCP 连接上开始独立的端到端 TLS 握手，Hub 只搬运密文。
use super::{load, request, websocket, HubConfig, REPLY_TIMEOUT};
use crate::error::{AppError, Result};
use crate::{client, http, tls, util};
use rustls::{ServerConnection, StreamOwned};
use serde_json::json;
use std::collections::HashMap;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const ADDR: &str = "hub://";
const HEARTBEAT: Duration = Duration::from_secs(5);
const PING: [u8; 32] = [0; 32];
pub(super) const CLAIM: Duration = Duration::from_secs(10);
pub(super) const IDLE: Duration = Duration::from_secs(1800);
const MAX_LISTENERS: usize = 32;
type Control = StreamOwned<ServerConnection, TcpStream>;

struct Pending {
    owner: String,
    tx: mpsc::SyncSender<TcpStream>,
}

#[derive(Default)]
pub(super) struct Registry {
    listeners: Mutex<HashMap<String, Arc<mpsc::SyncSender<String>>>>,
    pending: Mutex<HashMap<String, Pending>>,
}

fn ready(s: &mut Control) -> Result<()> {
    http::write_head(s, 200, "application/octet-stream")?;
    s.flush()?;
    Ok(())
}

impl Registry {
    pub fn online(&self, fp: &str) -> bool {
        self.listeners.lock().unwrap().contains_key(fp)
    }

    pub fn listen(&self, fp: String, s: &mut Control) -> Result<()> {
        let (tx, rx) = mpsc::sync_channel::<String>(16);
        let tx = Arc::new(tx);
        {
            let mut map = self.listeners.lock().unwrap();
            if map.len() >= MAX_LISTENERS && !map.contains_key(&fp) {
                return Err(AppError::new("busy", "hub relay listener limit reached"));
            }
            map.insert(fp.clone(), tx.clone());
        }
        // 新连接可替换断网后残留的同指纹控制连接；旧线程退出时不可删除新连接。
        let active = || {
            self.listeners
                .lock()
                .unwrap()
                .get(&fp)
                .is_some_and(|t| Arc::ptr_eq(t, &tx))
        };
        if ready(s).is_ok() {
            while active() {
                let msg = rx.recv_timeout(HEARTBEAT).ok();
                let data = msg.as_ref().map_or(PING.as_slice(), |id| id.as_bytes());
                if s.write_all(data).and_then(|_| s.flush()).is_err() {
                    break;
                }
                if msg.is_none() {
                    let mut ack = [0];
                    if s.read_exact(&mut ack).is_err() || ack != [1] {
                        break;
                    }
                }
            }
        }
        let mut map = self.listeners.lock().unwrap();
        if map.get(&fp).is_some_and(|t| Arc::ptr_eq(t, &tx)) {
            map.remove(&fp);
        }
        Ok(())
    }

    pub fn dial(&self, fp: &str, s: &mut Control) -> Result<()> {
        let listener = self
            .listeners
            .lock()
            .unwrap()
            .get(fp)
            .cloned()
            .ok_or_else(|| {
                AppError::connect("peer relay offline; check `agent-cli-x hub status` on the peer")
            })?;
        let id = util::random_hex(16);
        let (tx, rx) = mpsc::sync_channel(1);
        self.pending.lock().unwrap().insert(
            id.clone(),
            Pending {
                owner: fp.into(),
                tx,
            },
        );
        let result = listener
            .try_send(id.clone())
            .map_err(|_| AppError::new("busy", "peer relay queue full"))
            .and_then(|_| {
                rx.recv_timeout(CLAIM)
                    .map_err(|_| AppError::connect("peer did not accept relay in time"))
            });
        self.pending.lock().unwrap().remove(&id);
        let peer = result?;
        ready(s)?;
        bridge(&s.sock, &peer);
        Ok(())
    }

    pub fn accept(&self, fp: &str, ticket: &str, s: &mut Control) -> Result<()> {
        let pending = {
            let mut map = self.pending.lock().unwrap();
            if map.get(ticket).is_none_or(|p| p.owner != fp) {
                return Err(AppError::denied("invalid or expired relay ticket"));
            }
            map.remove(ticket).unwrap()
        };
        let tcp = s.sock.try_clone()?;
        ready(s)?;
        // 先等 serve 读完最后一条 Hub TLS 记录，避免预读吞掉调用方的 ClientHello。
        let mut ack = [0];
        if s.read_exact(&mut ack).is_ok() && ack == [1] {
            let _ = pending.tx.send(tcp);
        }
        Ok(())
    }
}

// 一侧可能长时间只读（下载）或只写（上传），按双向合计空闲时间回收。
fn bridge(a: &TcpStream, b: &TcpStream) {
    let last = Mutex::new(Instant::now());
    let pump = |mut from: &TcpStream, mut to: &TcpStream| {
        let mut buf = [0u8; 32 * 1024];
        loop {
            match from.read(&mut buf) {
                Ok(0) => {
                    let _ = to.shutdown(Shutdown::Write);
                    return;
                }
                Ok(n) => {
                    if to.write_all(&buf[..n]).is_err() {
                        break;
                    }
                    *last.lock().unwrap() = Instant::now();
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e)
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
                        && last.lock().unwrap().elapsed() < IDLE =>
                {
                    continue
                }
                Err(_) => break,
            }
        }
        let _ = from.shutdown(Shutdown::Both);
        let _ = to.shutdown(Shutdown::Both);
    };
    thread::scope(|scope| {
        if thread::Builder::new()
            .spawn_scoped(scope, || pump(a, b))
            .is_ok()
        {
            pump(b, a);
        }
    });
}

pub fn dial(cfg: &HubConfig, fp: &str, timeout: Duration) -> Result<client::Stream> {
    let path = "/v1/hub/dial";
    let body = json!({"fingerprint": fp});
    let tcp = if websocket::is_url(&cfg.addr) {
        websocket::relay(cfg, path, &body, None)?.0
    } else {
        request(cfg, path, &body, None)?.into_inner().sock
    };
    let (s, _) = client::handshake(tcp, ADDR, Some(fp), None, REPLY_TIMEOUT)?;
    s.sock.set_read_timeout(Some(timeout))?;
    Ok(s)
}

pub fn accept(home: &Path, cfg: &HubConfig, ticket: &str) -> Result<(TcpStream, String)> {
    let path = "/v1/hub/accept";
    let body = json!({"ticket": ticket});
    let identity = Some(tls::identity(home)?);
    if websocket::is_url(&cfg.addr) {
        let relay = websocket::relay(cfg, path, &body, identity)?;
        verify_config(home, cfg)?;
        return Ok(relay);
    }
    let mut s = request(cfg, path, &body, identity)?.into_inner();
    verify_config(home, cfg)?;
    s.write_all(&[1])?;
    s.flush()?;
    let source = s
        .sock
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_default();
    Ok((s.sock, source))
}

fn verify_config(home: &Path, cfg: &HubConfig) -> Result<()> {
    if load(home)?.as_ref() != Some(cfg) {
        return Err(AppError::connect("hub configuration changed"));
    }
    Ok(())
}

fn listen(home: &Path, cfg: &HubConfig, incoming: &impl Fn(HubConfig, String)) -> Result<()> {
    if websocket::is_url(&cfg.addr) {
        return websocket::listen(home, cfg, incoming);
    }
    let mut s = request(
        cfg,
        "/v1/hub/listen",
        &json!({}),
        Some(tls::identity(home)?),
    )?;
    s.get_ref().sock.set_read_timeout(Some(HEARTBEAT * 3))?;
    crate::slog!("hub {}: relay connected", cfg.addr);
    loop {
        let mut buf = PING;
        s.read_exact(&mut buf)?;
        if load(home)?.as_ref() != Some(cfg) {
            return Ok(());
        }
        if buf == PING {
            s.get_mut().write_all(&[1])?;
            s.get_mut().flush()?;
        } else if buf.iter().all(u8::is_ascii_hexdigit) {
            incoming(cfg.clone(), String::from_utf8(buf.to_vec()).unwrap());
        } else {
            return Err(io::Error::from(ErrorKind::InvalidData).into());
        }
    }
}

/// 与地址上报相互独立。允许只监听回环的 serve 显式启用反向连接。
pub fn start(home: &Path, incoming: impl Fn(HubConfig, String) + Send + 'static) {
    let home = home.to_owned();
    thread::spawn(move || {
        let mut fails = 0u32;
        loop {
            let Some(cfg) = load(&home).ok().flatten().filter(|c| c.relay) else {
                fails = 0;
                thread::sleep(HEARTBEAT);
                continue;
            };
            let since = Instant::now();
            if let Err(e) = listen(&home, &cfg, &incoming) {
                if since.elapsed() > HEARTBEAT * 2 {
                    fails = 0;
                }
                if fails == 0 {
                    crate::slog!("hub relay disconnected, retrying: {e}");
                }
                fails = (fails + 1).min(5);
                for _ in 0..(1 << (fails - 1)) {
                    thread::sleep(Duration::from_secs(1));
                    if load(&home).ok().flatten().as_ref() != Some(&cfg) {
                        break;
                    }
                }
            }
        }
    });
}
