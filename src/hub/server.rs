//! Hub 服务端：地址记录与密钥保存在 `<home>/hub/`。中继连接与票据只保留在内存中。

use super::{relay, DEFAULT_PORT, MAX_ADDRS};
use crate::error::{AppError, Result};
use crate::{http, netif, server::log, tls, util};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const MAX_CONNECTIONS: usize = 64;
const MAX_BODY: usize = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_NODES: usize = 1000;
/// 登记表满时，清除这么久没有上报的机器。
const STALE_SECS: u64 = 90 * 86_400;

#[derive(Serialize, Deserialize, Clone, Debug)]
struct Node {
    name: String,
    addrs: Vec<String>,
    /// 最近一次上报（Unix 秒，按 hub 的时钟）
    seen: u64,
}

struct Hub {
    key: String,
    tls: Arc<ServerConfig>,
    nodes: Mutex<BTreeMap<String, Node>>,
    path: PathBuf,
    active: AtomicUsize,
    relay: relay::Registry,
}

/// hub 数据目录。
pub fn dir(home: &Path) -> PathBuf {
    home.join("hub")
}

/// 首次使用时生成证书与接入密钥；返回（接入密钥, 证书指纹）。
fn ensure_files(dir: &Path) -> Result<(String, String)> {
    fs::create_dir_all(dir)?;
    if !dir.join("cert.der").exists() || !dir.join("key.der").exists() {
        tls::generate(dir)?;
    }
    let key_path = dir.join("join-key");
    if !key_path.exists() {
        util::atomic_write(&key_path, util::random_hex(24).as_bytes())?;
        util::restrict_permissions(&key_path);
    }
    let key = fs::read_to_string(&key_path)?.trim().to_string();
    if key.len() < 16 {
        return Err(AppError::config(format!(
            "{} is too short (min 16 characters); delete it to generate a new one",
            key_path.display()
        )));
    }
    Ok((key, tls::local_fingerprint(dir)?))
}

fn invite_host(host: &str) -> Result<String> {
    let raw = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = raw.parse::<std::net::Ipv6Addr>() {
        return Ok(format!("[{ip}]"));
    }
    if host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Ok(host.into());
    }
    Err(AppError::bad_request(
        "use --host with a DNS name or IP and --port for the port",
    ))
}

/// 其他机器加入 hub 的命令，以及其他候选地址。本机没有运行过 hub、但加入了别处的 hub 时，
/// 给出那个 hub 的命令：接入密钥本来就保存在每台已加入的机器上。
pub fn invite(home: &Path, host: Option<&str>, port: u16) -> Result<(String, Vec<String>)> {
    if !dir(home).join("join-key").exists() {
        if let Some(c) = super::load(home)? {
            let pin = if super::websocket::is_url(&c.addr) {
                String::new()
            } else {
                format!(" --fingerprint {}", c.fingerprint)
            };
            return Ok((
                format!("agent-cli-x hub join {} --key {}{pin}", c.addr, c.key),
                Vec::new(),
            ));
        }
    }
    let (ip, others) = match host {
        Some(host) => (invite_host(host)?, Vec::new()),
        None => {
            let (best, others) = netif::pair_ips();
            (best.unwrap_or_else(|| "<hub-IP>".into()), others)
        }
    };
    let (key, fp) = ensure_files(&dir(home))?;
    let at = if port == DEFAULT_PORT {
        ip
    } else {
        format!("{ip}:{port}")
    };
    Ok((
        format!("agent-cli-x hub join {at} --key {key} --fingerprint {fp}"),
        others,
    ))
}

/// 前台运行 hub（由服务管理器托管）。
pub fn serve(home: &Path, listen: &str) -> Result<()> {
    let dir = dir(home);
    log::init(&dir);
    let hub = Hub::open(&dir)?;
    let listener = TcpListener::bind(listen)
        .map_err(|e| AppError::io(format!("hub: listen on {listen} failed: {e}")))?;
    crate::slog!(
        "agent-cli-x {} hub serving on {listen} (pid {}), {} machines on record",
        http::VERSION,
        std::process::id(),
        hub.lock().len()
    );
    run(Arc::new(hub), listener);
    Ok(())
}

fn run(hub: Arc<Hub>, listener: TcpListener) {
    for tcp in listener.incoming() {
        let Ok(tcp) = tcp else {
            // 例如文件描述符用尽：稍等再试，避免空转
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        if hub.active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            hub.active.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let permit = Permit(Arc::clone(&hub));
        // spawn 失败时闭包被销毁，名额随 permit 归还
        let _ = thread::Builder::new().spawn(move || {
            let permit = permit;
            handle(&permit.0, tcp);
        });
    }
}

struct Permit(Arc<Hub>);
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

fn handle(hub: &Hub, tcp: TcpStream) {
    let ip = tcp.peer_addr().map(|a| a.ip().to_string()).ok();
    let _ = tcp.set_read_timeout(Some(IO_TIMEOUT));
    let _ = tcp.set_write_timeout(Some(IO_TIMEOUT));
    let _ = tcp.set_nodelay(true);
    let Ok(conn) = ServerConnection::new(Arc::clone(&hub.tls)) else {
        return;
    };
    let mut conn = BufReader::new(StreamOwned::new(conn, tcp));
    let result = (|| {
        let mut req = http::read_request_head(&mut conn)?;
        // 请求体很小且有上限，先读完再鉴权：留着未读数据就关闭会让 Windows 调用方收到 RST
        req.body = http::read_body(&mut conn, req.content_length, MAX_BODY)?;
        let got = req
            .header("authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or("");
        if !util::ct_eq(got.as_bytes(), hub.key.as_bytes()) {
            thread::sleep(Duration::from_millis(300));
            return Err(AppError::auth(
                "wrong join key; get the current command with `agent-cli-x hub invite` on the hub machine",
            ));
        }
        let body: Value = serde_json::from_slice(&req.body)
            .map_err(|e| AppError::bad_request(format!("invalid JSON: {e}")))?;
        // 身份只取自已验证握手签名的证书，不能由请求体指定。
        let owner = || {
            conn.get_ref()
                .conn
                .peer_certificates()
                .and_then(|c| c.first())
                .map(|cert| tls::fingerprint(cert.as_ref()))
                .ok_or_else(|| AppError::bad_request("machine certificate required"))
        };
        match req.path.as_str() {
            "/v1/hub/report" => hub.report(&owner()?, &body, ip.as_deref()).map(Some),
            "/v1/hub/lookup" => Ok(Some(hub.lookup(&body))),
            "/v1/hub/listen" => {
                let fp = owner()?;
                hub.relay.listen(fp, conn.get_mut())?;
                Ok(None)
            }
            "/v1/hub/accept" => {
                let fp = owner()?;
                hub.relay.accept(
                    &fp,
                    body["ticket"].as_str().unwrap_or_default(),
                    conn.get_mut(),
                )?;
                Ok(None)
            }
            "/v1/hub/dial" => {
                let fp = body["fingerprint"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                hub.relay.dial(&fp, conn.get_mut())?;
                Ok(None)
            }
            other => Err(AppError::not_found(format!("unknown endpoint {other}"))),
        }
    })();
    let s = conn.get_mut();
    let _ = match result {
        Ok(None) => return, // 已升级连接，不再向裸 TCP 写控制层 TLS 记录
        Ok(Some(v)) => http::write_json(s, 200, &v),
        Err(e) => http::write_error(s, &e),
    };
    s.conn.send_close_notify();
    let _ = s.flush();
}

fn valid_addr(a: &str) -> bool {
    a.len() <= 255
        && a.chars().all(|c| c.is_ascii_graphic())
        && a.rsplit_once(':')
            .is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok_and(|p| p > 0))
}

/// 连到 hub 所用的网卡最可能也被其他机器访问到：来源地址已在列表中就提到最前，
/// 不在列表中（经过 NAT 等）则放到最后备用。
fn prefer_source(addrs: &mut Vec<String>, ip: Option<&str>) {
    let Some(ip) = ip.filter(|i| !i.starts_with("127.") && !i.contains(':')) else {
        return;
    };
    if let Some(i) = addrs
        .iter()
        .position(|a| a.rsplit_once(':').is_some_and(|(h, _)| h == ip))
    {
        let a = addrs.remove(i);
        addrs.insert(0, a);
    } else if let Some((_, port)) = addrs.first().and_then(|a| a.rsplit_once(':')) {
        let a = format!("{ip}:{port}");
        addrs.push(a);
    }
}

impl Hub {
    fn open(dir: &Path) -> Result<Self> {
        let (key, _) = ensure_files(dir)?;
        let path = dir.join("nodes.json");
        // 登记表损坏时从空表开始：各机器最多 10 分钟内会重新上报
        let nodes = match fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                crate::slog!("hub: {} unreadable, starting empty: {e}", path.display());
                BTreeMap::new()
            }),
            Err(_) => BTreeMap::new(),
        };
        Ok(Self {
            key,
            tls: tls::hub_server_config(dir)?,
            nodes: Mutex::new(nodes),
            path,
            active: AtomicUsize::new(0),
            relay: relay::Registry::default(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Node>> {
        self.nodes.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn report(&self, fp: &str, body: &Value, ip: Option<&str>) -> Result<Value> {
        let name = body["name"].as_str().unwrap_or_default();
        let mut addrs: Vec<String> = body["addrs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(str::to_string))
            .collect();
        if addrs.is_empty() || addrs.len() > MAX_ADDRS || !addrs.iter().all(|a| valid_addr(a)) {
            return Err(AppError::bad_request(format!(
                "addrs must be 1-{MAX_ADDRS} host:port entries"
            )));
        }
        // 名称只用于日志与人工查看；没配置 node_name 时是主机名，可能含非 ASCII 字符
        let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
        prefer_source(&mut addrs, ip);
        let now = util::unix_now();
        let mut nodes = self.lock();
        if nodes.len() >= MAX_NODES && !nodes.contains_key(fp) {
            nodes.retain(|_, n| now.saturating_sub(n.seen) < STALE_SECS);
            if nodes.len() >= MAX_NODES {
                return Err(AppError::new("busy", "hub is full"));
            }
        }
        if nodes.get(fp).is_none_or(|old| old.addrs != addrs) {
            crate::slog!("hub: {name} is at {}", addrs.join(", "));
        }
        let node = Node {
            name,
            addrs,
            seen: now,
        };
        nodes.insert(fp.to_string(), node);
        let data = serde_json::to_vec_pretty(&*nodes).unwrap_or_default();
        // 写盘失败不影响在线查询，只是重启后要等机器重新上报
        if let Err(e) = util::atomic_write(&self.path, &data) {
            crate::slog!("hub: cannot save {}: {e}", self.path.display());
        }
        Ok(json!({"ok": true}))
    }

    fn lookup(&self, body: &Value) -> Value {
        let fp = body["fingerprint"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let online = self.relay.online(&fp);
        match self.lock().get(&fp) {
            Some(n) => json!({
                "found": true,
                "relay_online": online,
                "addrs": n.addrs,
                "seen_secs": util::unix_now().saturating_sub(n.seen),
            }),
            None => json!({"found": false, "relay_online": online}),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{lookup, report, HubConfig};
    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn start(dir: &Path) -> HubConfig {
        let hub = Hub::open(dir).unwrap();
        let key = hub.key.clone();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        thread::spawn(move || run(Arc::new(hub), l));
        HubConfig {
            addr,
            key,
            fingerprint: tls::local_fingerprint(dir).unwrap(),
            advertise: Vec::new(),
            relay: false,
        }
    }

    #[test]
    fn records_only_the_certificate_owner_and_survives_restart() {
        let tmp =
            Tmp(std::env::temp_dir().join(format!("agent-cli-x-hub-{}", util::random_hex(6))));
        let (hub_dir, a, b) = (tmp.0.join("hub"), tmp.0.join("a"), tmp.0.join("b"));
        let (fp_a, fp_b) = (tls::generate(&a).unwrap(), tls::generate(&b).unwrap());
        let cfg = start(&hub_dir);

        assert_eq!(lookup(&cfg, &fp_a).unwrap(), None);
        report(&a, &cfg, "a", &["10.0.0.1:1".into()]).unwrap();
        report(&b, &cfg, "b", &["10.0.0.2:1".into()]).unwrap();
        report(&a, &cfg, "a", &["10.0.0.9:1".into()]).unwrap();
        assert_eq!(lookup(&cfg, &fp_a).unwrap().unwrap().addrs, ["10.0.0.9:1"]);
        assert_eq!(lookup(&cfg, &fp_b).unwrap().unwrap().addrs, ["10.0.0.2:1"]);

        // 不带证书不能上报，即使在请求里声称自己是谁
        let claim = json!({"name": "a", "addrs": ["6.6.6.6:1"], "fingerprint": fp_a});
        let e = super::super::call(&cfg, "/v1/hub/report", &claim, None).unwrap_err();
        assert_eq!(e.code, "bad_request", "{e}");
        let e = report(&a, &cfg, "a", &["no-port".into()]).unwrap_err();
        assert_eq!(e.code, "bad_request", "{e}");
        assert_eq!(lookup(&cfg, &fp_a).unwrap().unwrap().addrs, ["10.0.0.9:1"]);

        // 密钥错误、证书不符分别报错
        let wrong_key = HubConfig {
            key: "x".repeat(48),
            ..cfg.clone()
        };
        assert_eq!(lookup(&wrong_key, &fp_a).unwrap_err().code, "auth");
        let wrong_pin = HubConfig {
            fingerprint: fp_b.clone(),
            ..cfg
        };
        assert_eq!(lookup(&wrong_pin, &fp_a).unwrap_err().code, "fingerprint");

        // 用同一数据目录再起一个：记录仍在
        let again = start(&hub_dir);
        assert_eq!(
            lookup(&again, &fp_a).unwrap().unwrap().addrs,
            ["10.0.0.9:1"]
        );
    }

    #[test]
    fn public_invite_host() {
        assert_eq!(invite_host("hub.example.org").unwrap(), "hub.example.org");
        assert_eq!(invite_host("::1").unwrap(), "[::1]");
        for bad in [
            "",
            "--key",
            "host:80",
            "host;cmd",
            "host\ncmd",
            "host --key",
        ] {
            assert!(invite_host(bad).is_err());
        }
    }

    #[test]
    fn relay_checks_owner_ticket_and_inner_certificate() {
        use super::super::{request, save};
        use std::io::Read;
        let tmp =
            Tmp(std::env::temp_dir().join(format!("agent-cli-x-relay-{}", util::random_hex(6))));
        let (a, b) = (tmp.0.join("a"), tmp.0.join("b"));
        let fp = tls::generate(&a).unwrap();
        tls::generate(&b).unwrap();
        let mut cfg = start(&tmp.0.join("hub"));
        cfg.relay = true;
        save(&a, &cfg).unwrap();
        save(&b, &cfg).unwrap();
        assert!(request(&cfg, "/v1/hub/listen", &json!({}), None).is_err());
        let mut control = request(
            &cfg,
            "/v1/hub/listen",
            &json!({}),
            Some(tls::identity(&a).unwrap()),
        )
        .unwrap();
        let caller = cfg.clone();
        let task = thread::spawn(move || relay::dial(&caller, &fp, super::super::REPLY_TIMEOUT));
        let mut id = [0; 32];
        control.read_exact(&mut id).unwrap();
        let ticket = std::str::from_utf8(&id).unwrap();
        assert_eq!(
            relay::accept(&b, &cfg, ticket).unwrap_err().code,
            "policy_denied"
        );
        let (mut tcp, _) = relay::accept(&a, &cfg, ticket).unwrap();
        assert_eq!(
            relay::accept(&a, &cfg, ticket).unwrap_err().code,
            "policy_denied"
        );
        // 反向连接确由 A 建立，但若内层换成 B 的证书，调用方仍拒绝。
        let mut wrong = ServerConnection::new(tls::server_config(&b).unwrap().0).unwrap();
        let _ = wrong.complete_io(&mut tcp);
        assert_eq!(task.join().unwrap().unwrap_err().code, "fingerprint");
    }

    #[test]
    fn source_address_goes_first_or_last() {
        let mut a: Vec<String> = vec!["10.0.0.1:5".into(), "192.168.1.2:5".into()];
        prefer_source(&mut a, Some("192.168.1.2"));
        assert_eq!(a, ["192.168.1.2:5", "10.0.0.1:5"]);
        prefer_source(&mut a, Some("127.0.0.1"));
        prefer_source(&mut a, Some("::1"));
        assert_eq!(a.len(), 2);
        prefer_source(&mut a, Some("172.16.0.9"));
        assert_eq!(a[2], "172.16.0.9:5");
    }
}
