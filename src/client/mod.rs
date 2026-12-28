//! 客户端：短连接 HTTPS（证书指纹固定），一次调用一个请求。

pub mod admin;
pub mod desktop;
pub mod forward;
pub mod multi;
pub mod output;
pub mod proxy;
pub mod transfer;
pub mod upgrade;

use crate::config::{self, Peer};
use crate::error::{AppError, Result};
use crate::{http, hub, tls};
use rustls::pki_types::ServerName;
use rustls::{ClientConnection, StreamOwned};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 每个进程只提示一次版本不一致。
static VERSION_WARN: AtomicBool = AtomicBool::new(true);

/// 关闭版本不一致提示（upgrade / doctor 会自己报告版本）。
pub fn disable_version_warning() {
    VERSION_WARN.store(false, Ordering::SeqCst);
}

pub type Stream = StreamOwned<ClientConnection, TcpStream>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// 建立 TLS 连接并完成握手，返回连接与对端证书指纹。
pub fn connect(addr: &str, pin: Option<&str>, read_timeout: Duration) -> Result<(Stream, String)> {
    connect_with(addr, pin, None, CONNECT_TIMEOUT, read_timeout)
}

/// 同 [`connect`]，可指定连接超时，并附带本机证书（向 hub 上报时证明身份）。
pub fn connect_with(
    addr: &str,
    pin: Option<&str>,
    identity: Option<tls::Identity>,
    connect_timeout: Duration,
    read_timeout: Duration,
) -> Result<(Stream, String)> {
    let sock_addr = addr
        .to_socket_addrs()
        .map_err(|e| AppError::connect(format!("invalid address {addr}: {e}")))?
        .next()
        .ok_or_else(|| AppError::connect(format!("cannot resolve address {addr}")))?;
    let tcp = TcpStream::connect_timeout(&sock_addr, connect_timeout).map_err(|e| {
        AppError::connect(format!(
            "cannot connect to {addr}: {e} (check that `agent-cli-x serve` is running on the peer and its firewall allows it: `agent-cli-x firewall open` there)"
        ))
    })?;
    handshake(tcp, addr, pin, identity, read_timeout)
}

/// 直连与中继共用同一套对端证书验证。
pub(crate) fn handshake(
    tcp: TcpStream,
    addr: &str,
    pin: Option<&str>,
    identity: Option<tls::Identity>,
    read_timeout: Duration,
) -> Result<(Stream, String)> {
    let _ = tcp.set_read_timeout(Some(read_timeout));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(60)));
    let _ = tcp.set_nodelay(true);
    let (cfg, verifier) = tls::client_config(pin, identity)?;
    let name = ServerName::try_from("agent-cli-x").expect("static name is valid");
    let conn = ClientConnection::new(cfg, name).map_err(|e| AppError::internal(e.to_string()))?;
    let mut s = StreamOwned::new(conn, tcp);
    while s.conn.is_handshaking() {
        if let Err(e) = s.conn.complete_io(&mut s.sock) {
            let msg = e.to_string();
            if msg.contains(tls::MISMATCH_TAG) {
                let seen = verifier.seen.lock().unwrap().clone().unwrap_or_default();
                return Err(AppError::fingerprint(format!(
                    "{addr} certificate fingerprint differs from the registered one (now {seen}). The peer may have re-run init, or it may be impersonated; \
verify with `agent-cli-x fingerprint` on the peer, then re-register with `agent-cli-x peer add`"
                )));
            }
            return Err(AppError::connect(handshake_error(addr, &e)));
        }
    }
    let fp = verifier.seen.lock().unwrap().clone().unwrap_or_default();
    Ok((s, fp))
}

/// TCP 已连上但 TLS 握手失败：按错误类型说明可能原因与下一步。
fn handshake_error(addr: &str, e: &std::io::Error) -> String {
    let base = format!("TLS handshake with {addr} failed: {e}");
    let hint = match e.kind() {
        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted => {
            "TCP connected but the other side closed before finishing the handshake: this port may not be agent-cli-x serve (e.g. a port forward/proxy remains after the backend serve exited)"
        }
        ErrorKind::WouldBlock | ErrorKind::TimedOut => {
            "TCP connected but no TLS response: another program may hold the port, or the peer serve is stuck"
        }
        ErrorKind::InvalidData => "the reply is not TLS: this port is probably used by another program",
        _ => return base,
    };
    format!(
        "{base}. {hint}. Check the latest log in ~/.agent-cli-x/serve-logs/ on the peer (serve states the reason for config errors), or run `agent-cli-x doctor` there"
    )
}

/// JSON 响应以断连结束。提前拒绝请求时，未读的上传数据可能使 TCP 以 RST 结束；
/// 仅当已收到完整 JSON 时保留响应，残缺响应与超时仍按连接错误返回。
pub fn read_all<R: Read>(r: &mut R, out: &mut Vec<u8>) -> Result<()> {
    match r.read_to_end(out) {
        Ok(_) => Ok(()),
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
            ) && !out.is_empty()
                && serde_json::from_slice::<Value>(out).is_ok() =>
        {
            Ok(())
        }
        Err(e) => Err(map_io(e)),
    }
}

/// 写入失败后放弃待发送的 TLS 记录，让读取响应时不再重试已失败的请求体。
/// 双向 TLS 的读写序列相互独立；对端可能已发来能说明失败原因的 HTTP 响应。
fn discard_pending_writes(s: &mut Stream) {
    let mut sink = std::io::sink();
    while s.conn.wants_write() {
        if !matches!(s.conn.write_tls(&mut sink), Ok(n) if n > 0) {
            break;
        }
    }
}

pub fn map_io(e: std::io::Error) -> AppError {
    match e.kind() {
        ErrorKind::WouldBlock | ErrorKind::TimedOut => AppError::new(
            "timeout",
            format!("timed out waiting for peer response: {e}"),
        ),
        _ => AppError::connect(format!("connection lost: {e}")),
    }
}

pub struct Client {
    pub name: String,
    peer: Peer,
    /// 最近一次响应里对端报告的版本。
    remote_version: Mutex<Option<String>>,
    /// 当前使用的地址：初始为登记的地址，经 hub 找回后更新。
    addr: Mutex<String>,
    /// 连不上时是否向 hub 查询新地址。只对已登记的对端开启：核对用户给定的地址
    /// （peer add / peer set --addr / set-port）时不能悄悄换成别的地址。
    use_hub: bool,
    /// 上次查询 hub 未果的时间：等待重启等反复重连的场景不必每次都查。
    hub_tried: Mutex<Option<Instant>>,
    /// 同一命令的后续连接复用已成功的中继路径，不改 peers.toml。
    via_relay: AtomicBool,
}

/// 同一个 Client 查询 hub 未果后，间隔这么久才再查。
const HUB_RETRY: Duration = Duration::from_secs(30);

impl Client {
    pub fn load(name: &str) -> Result<Self> {
        if multi::is_multi(name) {
            return Err(AppError::bad_request(format!(
                "`{name}`: this command takes one peer at a time (multiple peers only for exec / info / upgrade / restart)"
            )));
        }
        let peers = config::load_peers(&config::home_dir())?;
        let peer = peers.peers.get(name).cloned().ok_or_else(|| {
            let known: Vec<_> = peers.peers.keys().cloned().collect();
            AppError::config(format!(
                "unknown peer `{name}` (registered: {}). Run `agent-cli-x peer add` first",
                if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                }
            ))
        })?;
        Ok(Self::from_peer(name, peer).with_hub())
    }

    pub fn from_peer(name: &str, peer: Peer) -> Self {
        Self {
            name: name.to_string(),
            addr: Mutex::new(peer.addr.clone()),
            peer,
            remote_version: Mutex::new(None),
            use_hub: false,
            hub_tried: Mutex::new(None),
            via_relay: AtomicBool::new(false),
        }
    }

    /// 连不上时允许经 hub 找回地址（同时更新 peers.toml 中登记的地址）。
    pub fn with_hub(mut self) -> Self {
        self.use_hub = true;
        self
    }

    pub fn addr(&self) -> String {
        self.addr.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// 连接对端。地址失效或已被别的机器占用时，经 hub 找回新地址再连。
    /// 失败都发生在握手阶段，请求尚未发出，因此换地址重连不会重复执行。
    fn open(&self, timeout: Duration) -> Result<Stream> {
        let addr = self.addr();
        if addr == hub::relay::ADDR {
            let cfg = hub::load(&config::home_dir())?
                .ok_or_else(|| AppError::config("run `agent-cli-x hub join` first"))?;
            return hub::relay::dial(&cfg, &self.peer.fingerprint, timeout);
        }
        if self.via_relay.load(Ordering::Relaxed) {
            if let Ok(Some(cfg)) = hub::load(&config::home_dir()) {
                if let Ok(s) = hub::relay::dial(&cfg, &self.peer.fingerprint, timeout) {
                    return Ok(s);
                }
            }
            self.via_relay.store(false, Ordering::Relaxed);
        }
        // 对端口无响应的网络，不能把 exec 的长超时用在握手上。
        let joined = self.use_hub && hub::config_path(&config::home_dir()).exists();
        let mut err = match connect_with(
            &addr,
            Some(&self.peer.fingerprint),
            None,
            if joined {
                hub::CONNECT_TIMEOUT
            } else {
                CONNECT_TIMEOUT
            },
            if joined {
                timeout.min(hub::REPLY_TIMEOUT)
            } else {
                timeout
            },
        ) {
            Ok((s, _)) => {
                if joined {
                    s.sock.set_read_timeout(Some(timeout))?;
                }
                return Ok(s);
            }
            Err(e) => e,
        };
        if !self.use_hub || !matches!(err.code.as_str(), "connect" | "fingerprint") {
            return Err(err);
        }
        {
            let tried = self.hub_tried.lock().unwrap_or_else(|e| e.into_inner());
            if tried.is_some_and(|t| t.elapsed() < HUB_RETRY) {
                return Err(err);
            }
        }
        match self.locate(&addr, timeout) {
            Ok(s) => {
                *self.hub_tried.lock().unwrap_or_else(|e| e.into_inner()) = None;
                Ok(s)
            }
            Err(note) => {
                *self.hub_tried.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                if !note.is_empty() {
                    err.message.push_str(&format!(" [{note}]"));
                }
                Err(err)
            }
        }
    }

    /// 经 hub 找到新地址并连上；失败时返回附在原错误后的说明（未加入 hub 时为空）。
    fn locate(&self, old: &str, timeout: Duration) -> std::result::Result<Stream, String> {
        let home = config::home_dir();
        let cfg = match hub::load(&home) {
            Ok(Some(c)) => c,
            Ok(None) => return Err(String::new()),
            Err(e) => return Err(e.message),
        };
        let found = match hub::lookup(&cfg, &self.peer.fingerprint) {
            Ok(Some(f)) => f,
            Ok(None) => return Err(format!("hub {}: no record of this machine", cfg.addr)),
            Err(e) => return Err(format!("address lookup failed: {}", e.message)),
        };
        let seen = hub::ago(found.seen_secs);
        let others: Vec<&str> = found
            .addrs
            .iter()
            .map(String::as_str)
            .filter(|a| *a != old)
            .collect();
        let start = Instant::now();
        for addr in &others {
            // 可中继时限制搜索内网地址的总耗时，避免每块网卡都等满超时。
            if found.relay_online && start.elapsed() >= hub::CONNECT_TIMEOUT {
                break;
            }
            let Ok((s, _)) = connect_with(
                addr,
                Some(&self.peer.fingerprint),
                None,
                hub::CONNECT_TIMEOUT,
                hub::REPLY_TIMEOUT,
            ) else {
                continue;
            };
            let _ = s.sock.set_read_timeout(Some(timeout));
            *self.addr.lock().unwrap_or_else(|e| e.into_inner()) = addr.to_string();
            let saved = match config::move_peer(&home, &self.peer.fingerprint, old, addr) {
                Ok(()) => "peers.toml updated".to_string(),
                Err(e) => format!("peers.toml not updated: {}", e.message),
            };
            eprintln!(
                "[agent-cli-x: {} moved {old} -> {addr}; {saved}]",
                self.name
            );
            return Ok(s);
        }
        if found.relay_online {
            let s = hub::relay::dial(&cfg, &self.peer.fingerprint, timeout)
                .map_err(|e| format!("hub relay failed: {}", e.message))?;
            self.via_relay.store(true, Ordering::Relaxed);
            return Ok(s);
        }
        Err(if others.is_empty() {
            format!("hub: same address, machine last reported {seen}")
        } else {
            format!(
                "hub: also tried {}, machine last reported {seen}",
                others.join(", ")
            )
        })
    }

    /// 展示对端信息时附上调用方维护的备注，以及对端能否反向访问本机（`reverse`）。
    pub fn info(&self, timeout: Duration) -> Result<Value> {
        self.query_info(self.open(timeout)?, false)
    }

    pub fn pairing_info(&self, timeout: Duration, others: &[String]) -> Result<(String, Value)> {
        let primary = self.addr();
        if others.is_empty() {
            return Ok((primary, self.query_info(self.open(timeout)?, true)?));
        }
        // 每个地址只做一次固定指纹的握手。仅连接失败可切换，指纹异常、发出请求后均不可重试。
        let probe = Duration::from_secs(3);
        let mut addrs = std::iter::once(&primary).chain(others).peekable();
        while let Some(addr) = addrs.next() {
            match connect_with(addr, Some(&self.peer.fingerprint), None, probe, probe) {
                Ok((stream, _)) => {
                    stream.sock.set_read_timeout(Some(timeout))?;
                    return Ok((addr.clone(), self.query_info(stream, true)?));
                }
                Err(e) if e.code == "connect" && addrs.peek().is_some() => continue,
                Err(mut e) => {
                    if e.code == "connect" {
                        e.message = format!(
                            "all {} pairing addresses failed, last error: {}",
                            others.len() + 1,
                            e.message
                        );
                    }
                    return Err(e);
                }
            }
        }
        unreachable!("pairing always includes the primary address")
    }

    fn query_info(&self, stream: Stream, pairing: bool) -> Result<Value> {
        let home = crate::config::home_dir();
        let mut body = match crate::tls::local_fingerprint(&home) {
            Ok(fp) => json!({"fingerprint": fp}),
            Err(_) => json!({}), // 本机没有 init，没有人能访问
        };
        // 仅主动配对时告知对方电脑名，常规 info 探测不重复上报。
        if pairing {
            body["pair_hostname"] = json!(crate::platform::hostname());
        }
        let mut info = self.call_on(stream, "/v1/info", &body)?;
        let hashes = info
            .as_object_mut()
            .and_then(|o| o.remove("registered_caller"));
        if let Some(r) = hashes.and_then(|h| reverse_access(&home, &h)) {
            info["reverse"] = r;
        }
        if let Some(remark) = &self.peer.remark {
            info["remark"] = json!(remark);
        }
        Ok(info)
    }

    /// 同一对端（同一 token 与证书指纹）换一个地址。
    pub fn with_addr(&self, addr: &str) -> Self {
        let mut peer = self.peer.clone();
        peer.addr = addr.to_string();
        Self::from_peer(&self.name, peer)
    }

    fn note_version(&self, head: &http::ResponseHead) {
        let Some(v) = head.header(http::VERSION_HEADER) else {
            return;
        };
        *self
            .remote_version
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(v.to_string());
        if v != http::VERSION && VERSION_WARN.swap(false, Ordering::SeqCst) {
            eprintln!(
                "[agent-cli-x: version mismatch: local {}, peer {} is {v}. Run `agent-cli-x upgrade {}` to align]",
                http::VERSION,
                self.name,
                self.name
            );
        }
    }

    /// 把服务端错误还原为 AppError；对端不认识接口且版本不同时，提示升级。
    fn remote_error(&self, v: &Value, status: u16) -> AppError {
        let mut e = http::remote_error(v, status);
        if e.code == "not_found"
            && (e.message.starts_with("未知接口") || e.message.starts_with("unknown endpoint"))
        {
            let rv = self
                .remote_version
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .unwrap_or_else(|| "?".into());
            if rv != http::VERSION {
                // 对端太旧：退出码 113（unsupported），让调用方不读文本也知道该先升级
                e.code = "unsupported".into();
                e.message.push_str(&format!(
                    " (peer version {rv} is older and does not support this; local {}. Run `agent-cli-x upgrade {}` first)",
                    http::VERSION,
                    self.name
                ));
            }
        }
        e
    }

    fn send(
        &self,
        path: &str,
        body: &Value,
        timeout: Duration,
    ) -> Result<(u16, BufReader<Stream>)> {
        self.send_on(self.open(timeout)?, path, body)
    }

    fn send_on(&self, mut s: Stream, path: &str, body: &Value) -> Result<(u16, BufReader<Stream>)> {
        let bytes = serde_json::to_vec(body).unwrap_or_default();
        let sent = http::write_request(&mut s, path, &self.peer.token, &bytes).map_err(map_io);
        if sent.is_err() {
            discard_pending_writes(&mut s);
        }
        let mut br = BufReader::new(s);
        let head = match http::read_response_head(&mut br) {
            Ok(head) => head,
            Err(e) => return Err(sent.err().unwrap_or(e)),
        };
        self.note_version(&head);
        // 拒绝响应比传输失败更准确；成功响应不能掩盖未发送完整的请求。
        if head.status == 200 {
            sent?;
        }
        Ok((head.status, br))
    }

    pub fn call(&self, path: &str, body: &Value, timeout: Duration) -> Result<Value> {
        self.call_on(self.open(timeout)?, path, body)
    }

    fn call_on(&self, stream: Stream, path: &str, body: &Value) -> Result<Value> {
        let (status, mut br) = self.send_on(stream, path, body)?;
        let mut data = Vec::new();
        read_all(&mut br, &mut data)?;
        let v: Value = serde_json::from_slice(&data)
            .map_err(|e| AppError::internal(format!("invalid JSON response: {e}")))?;
        if status != 200 {
            return Err(self.remote_error(&v, status));
        }
        Ok(v)
    }

    /// NDJSON 流式接口：每行回调一次。
    pub fn stream(
        &self,
        path: &str,
        body: &Value,
        timeout: Duration,
        mut on_line: impl FnMut(Value) -> Result<()>,
    ) -> Result<()> {
        let (status, mut br) = self.send(path, body, timeout)?;
        if status != 200 {
            let mut data = Vec::new();
            read_all(&mut br, &mut data)?;
            let v: Value = serde_json::from_slice(&data).unwrap_or(Value::Null);
            return Err(self.remote_error(&v, status));
        }
        let mut line = Vec::new();
        loop {
            line.clear();
            match br.read_until(b'\n', &mut line) {
                Ok(0) => return Ok(()),
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(()),
                Err(e) => return Err(map_io(e)),
            }
            if line.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            let v: Value = serde_json::from_slice(&line)
                .map_err(|e| AppError::internal(format!("invalid stream data: {e}")))?;
            on_line(v)?;
        }
    }

    /// 流式上传：先发请求头，再由 `write_body` 写入恰好 `len` 字节的请求体。
    pub fn upload(
        &self,
        path: &str,
        len: u64,
        timeout: Duration,
        write_body: impl FnOnce(&mut Stream) -> Result<()>,
    ) -> Result<Value> {
        let mut s = self.open(timeout)?;
        http::write_request_head(
            &mut s,
            path,
            &self.peer.token,
            len,
            "application/octet-stream",
        )
        .map_err(map_io)?;
        let body_res = write_body(&mut s).and_then(|_| s.flush().map_err(map_io));
        if body_res.is_err() {
            discard_pending_writes(&mut s);
        }
        // 服务端可能中途拒绝并关闭连接：即使写入失败，也优先读取它返回的错误
        let mut br = BufReader::new(s);
        let status = match http::read_response_head(&mut br) {
            Ok(head) => {
                self.note_version(&head);
                head.status
            }
            Err(e) => return Err(body_res.err().unwrap_or(e)),
        };
        let mut data = Vec::new();
        read_all(&mut br, &mut data)?;
        let v: Value = serde_json::from_slice(&data)
            .map_err(|e| AppError::internal(format!("invalid JSON response: {e}")))?;
        if status != 200 {
            return Err(self.remote_error(&v, status));
        }
        body_res?;
        Ok(v)
    }

    /// 长度未知的帧流上传（cp 中转用，对端需支持 put_stream）。
    /// 发送结束后关闭写方向，供服务端在提前拒绝时结束 drain；读取响应方向保持可用。
    pub fn upload_frames(
        &self,
        path: &str,
        timeout: Duration,
        write_body: impl FnOnce(&mut Stream) -> Result<()>,
    ) -> Result<Value> {
        let mut s = self.open(timeout)?;
        http::write_stream_request_head(&mut s, path, &self.peer.token).map_err(map_io)?;
        let written = write_body(&mut s);
        // 即使源端中断，也先尝试写完已经排队的 TLS 记录，保证后续 close_notify 的序号连续。
        let flushed = s.flush().map_err(map_io);
        if flushed.is_ok() {
            s.conn.send_close_notify();
            if s.flush().is_err() {
                discard_pending_writes(&mut s);
            }
        } else {
            // 丢弃过 TLS 记录后不能再发 close_notify：对端无法解密有序号缺口的记录。
            discard_pending_writes(&mut s);
        }
        let body_res = written.and(flushed);
        // 小流可能已全部发完才收到拒绝；服务端此时正 drain 到 EOF，必须始终结束写方向。
        let _ = s.sock.shutdown(std::net::Shutdown::Write);
        let mut br = BufReader::new(s);
        let head = match http::read_response_head(&mut br) {
            Ok(h) => h,
            Err(e) => return Err(body_res.err().unwrap_or(e)),
        };
        self.note_version(&head);
        let mut data = Vec::new();
        read_all(&mut br, &mut data)?;
        let v: Value = serde_json::from_slice(&data).unwrap_or(Value::Null);
        match (body_res, head.status) {
            // 服务端已回错误（例如权限不足提前拒绝）：以服务端为准
            (_, status) if status != 200 => Err(self.remote_error(&v, status)),
            (Err(e), _) => Err(e),
            (Ok(()), _) if v.is_null() => Err(AppError::internal("invalid JSON response")),
            (Ok(()), _) => Ok(v),
        }
    }

    /// 流式下载：返回定位在响应体开头的读取器。
    pub fn download(
        &self,
        path: &str,
        body: &Value,
        timeout: Duration,
    ) -> Result<BufReader<Stream>> {
        let (status, mut br) = self.send(path, body, timeout)?;
        if status != 200 {
            let mut data = Vec::new();
            read_all(&mut br, &mut data)?;
            let v: Value = serde_json::from_slice(&data).unwrap_or(Value::Null);
            return Err(self.remote_error(&v, status));
        }
        Ok(br)
    }
}

/// 上传过程中服务端是否已经发回应用数据或关闭了连接（不消费数据）。
/// 帧流上传成功时服务端只在读完结束帧后才响应，提前到达的应用数据必然是错误响应，
/// 调用方应停止发送、转去读取它。不能直接 peek socket：TLS 1.3 服务端握手后会主动
/// 发送会话票据，那不是响应；这里交给 rustls 解析后只看明文。
pub fn peer_replied(s: &mut Stream) -> bool {
    if s.sock.set_nonblocking(true).is_err() {
        return false;
    }
    let read = s.conn.read_tls(&mut s.sock);
    let _ = s.sock.set_nonblocking(false);
    match read {
        // 对端关闭了连接
        Ok(0) => true,
        Ok(_) => match s.conn.process_new_packets() {
            Ok(st) => st.plaintext_bytes_to_read() > 0 || st.peer_has_closed(),
            Err(_) => true,
        },
        Err(_) => false,
    }
}

/// 只做握手拿指纹，不发送任何凭据。
pub fn discover_fingerprint(addr: &str) -> Result<String> {
    let (mut s, fp) = connect(addr, None, CONNECT_TIMEOUT)?;
    s.conn.send_close_notify();
    let _ = s.flush();
    Ok(fp)
}

/// 对端登记了本机、且它持有的令牌仍然有效，才算能反向访问。`hashes` 是对端为本机保存的令牌的 sha256。
/// 返回 `{"access": bool, "token"?: 令牌名, "registered"?: true}`；`registered` 表示登记过但令牌已失效。
fn reverse_access(home: &std::path::Path, hashes: &Value) -> Option<Value> {
    use crate::{config, util};
    let hashes: Vec<&str> = hashes
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if hashes.is_empty() {
        return Some(json!({"access": false}));
    }
    let has = |sha: &str| hashes.iter().any(|h| h.eq_ignore_ascii_case(sha));
    let now = util::unix_now();
    let named = config::load_tokens(home)
        .ok()?
        .tokens
        .into_iter()
        .find(|(_, t)| !t.expired(now) && has(&t.sha256))
        .map(|(n, _)| n);
    let token = named.or_else(|| {
        let t = config::read_config_token(home)?;
        has(&util::sha256_hex(t.as_bytes())).then(|| config::DEFAULT_TOKEN_NAME.to_string())
    });
    Some(match token {
        Some(t) => json!({"access": true, "token": t}),
        None => json!({"access": false, "registered": true}),
    })
}

#[cfg(test)]
mod response_tests {
    use super::*;
    use std::io::{self, Cursor};

    struct InterruptedResponse {
        body: Cursor<Vec<u8>>,
        error: ErrorKind,
    }

    impl Read for InterruptedResponse {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.body.read(buf)? {
                0 => Err(io::Error::from(self.error)),
                n => Ok(n),
            }
        }
    }

    fn read_response(body: &[u8], error: ErrorKind) -> Result<Vec<u8>> {
        let mut source = InterruptedResponse {
            body: Cursor::new(body.to_vec()),
            error,
        };
        let mut data = Vec::new();
        read_all(&mut source, &mut data)?;
        Ok(data)
    }

    #[test]
    fn complete_json_survives_connection_reset() {
        let body = br#"{"error":{"code":"auth","message":"invalid token"}}"#;
        for error in [
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::UnexpectedEof,
        ] {
            assert_eq!(read_response(body, error).unwrap(), body);
        }
    }

    #[test]
    fn incomplete_responses_and_timeouts_remain_transport_errors() {
        for body in [b"".as_slice(), br#"{"error":"#] {
            assert_eq!(
                read_response(body, ErrorKind::ConnectionReset)
                    .unwrap_err()
                    .code,
                "connect"
            );
        }
        assert_eq!(
            read_response(b"{}", ErrorKind::TimedOut).unwrap_err().code,
            "timeout"
        );
    }
}
