//! 自托管 hub：按证书指纹查找地址，可选反向中继。两条路径都由对端验证 token。

pub mod relay;
pub mod server;
pub mod websocket;

use crate::error::{AppError, Result};
use crate::{client, config, http, netif, tls, util};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 47822;
/// 地址发现与中继使用短连接超时，避免阻塞命令。
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

/// serve 检查本机地址与 hub.toml 是否变化的间隔（只枚举网卡、读一个小文件）。
const TICK: Duration = Duration::from_secs(10);
/// 地址没变时的例行上报间隔，供 hub 记录最近在线时间。
const REFRESH: Duration = Duration::from_secs(600);
const MAX_BACKOFF: Duration = Duration::from_secs(300);
/// 一台机器最多上报的地址数。
pub const MAX_ADDRS: usize = 8;

/// `hub.toml`：本机使用的 hub（由 `hub join` 写入）。不放进 config.toml：旧版本会拒绝未知字段，
/// 而且只作为调用方的机器没有 config.toml。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct HubConfig {
    pub addr: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fingerprint: String,
    /// 固定上报这些地址，代替自动探测（端口映射、NAT 时使用）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub advertise: Vec<String>,
    /// 仅显式开启时接受经 Hub 转入的连接。旧配置保持原行为。
    #[serde(default)]
    pub relay: bool,
}

/// hub 上的一条记录。
#[derive(Debug, PartialEq)]
pub struct Found {
    /// 按优先级排列
    pub addrs: Vec<String>,
    /// 距最近一次上报的秒数
    pub seen_secs: u64,
    pub relay_online: bool,
}

pub fn config_path(home: &Path) -> PathBuf {
    home.join("hub.toml")
}

/// 未加入 hub 时返回 None。
pub fn load(home: &Path) -> Result<Option<HubConfig>> {
    let p = config_path(home);
    match fs::read_to_string(&p) {
        Ok(t) => toml::from_str(&t)
            .map(Some)
            .map_err(|e| AppError::config(format!("failed to parse {}: {e}", p.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn save(home: &Path, cfg: &HubConfig) -> Result<()> {
    fs::create_dir_all(home)?;
    let p = config_path(home);
    let body = toml::to_string(cfg).map_err(|e| AppError::internal(e.to_string()))?;
    let text = format!(
        "# Written by `agent-cli-x hub join`. Contains the hub join key; do not share.\n\n{body}"
    );
    util::atomic_write(&p, text.as_bytes())?;
    util::restrict_permissions(&p);
    Ok(())
}

/// 没写端口时补上 `port`（IPv6 地址需带方括号）。
pub fn with_default_port(addr: &str, port: u16) -> String {
    let a = addr.trim();
    let has_port = a
        .rsplit_once(':')
        .is_some_and(|(h, p)| !h.is_empty() && !h.ends_with(':') && p.parse::<u16>().is_ok());
    if has_port {
        a.to_string()
    } else {
        format!("{a}:{port}")
    }
}

/// Hub 请求统一固定证书和验证接入密钥；登记机器身份时附本机证书。
fn request(
    cfg: &HubConfig,
    path: &str,
    body: &Value,
    identity: Option<tls::Identity>,
) -> Result<BufReader<client::Stream>> {
    let fail = |e: AppError| {
        // connect 的提示是针对对端 serve 的，这里只保留错误原因
        let why = e.message.split(" (check that").next().unwrap_or_default();
        AppError::new(&e.code, format!("hub {}: {why}", cfg.addr))
    };
    let (mut s, _) = client::connect_with(
        &cfg.addr,
        Some(&cfg.fingerprint),
        identity,
        CONNECT_TIMEOUT,
        REPLY_TIMEOUT,
    )
    .map_err(|e| match e.code.as_str() {
        "fingerprint" => AppError::fingerprint(format!(
            "hub {} has a different certificate than the one joined; check with `agent-cli-x hub invite` on the hub machine, then re-run the join command it prints",
            cfg.addr
        )),
        _ => fail(e),
    })?;
    let bytes = serde_json::to_vec(body).unwrap_or_default();
    http::write_request(&mut s, path, &cfg.key, &bytes).map_err(|e| fail(client::map_io(e)))?;
    if path == "/v1/hub/dial" {
        s.sock
            .set_read_timeout(Some(relay::CLAIM + REPLY_TIMEOUT))?;
    }
    let mut br = BufReader::new(s);
    let head = http::read_response_head(&mut br).map_err(fail)?;
    if head.status == 200 {
        return Ok(br);
    }
    let v = reply(cfg, br).map_err(fail)?;
    Err(fail(http::remote_error(&v, head.status)))
}

fn reply(cfg: &HubConfig, br: BufReader<client::Stream>) -> Result<Value> {
    use std::io::Read;
    let mut data = Vec::new();
    client::read_all(&mut br.take(32 * 1024), &mut data)?;
    let v: Value = serde_json::from_slice(&data)
        .map_err(|e| AppError::internal(format!("hub {}: invalid reply: {e}", cfg.addr)))?;
    Ok(v)
}

fn call(
    cfg: &HubConfig,
    path: &str,
    body: &Value,
    identity: Option<tls::Identity>,
) -> Result<Value> {
    if websocket::is_url(&cfg.addr) {
        return websocket::call(cfg, path, body, identity);
    }
    reply(cfg, request(cfg, path, body, identity)?)
}

/// 保存前探测能力。旧 Hub 仍支持普通 join。
pub fn verify(cfg: &HubConfig) -> Result<()> {
    let v = call(
        cfg,
        "/v1/hub/lookup",
        &json!({"fingerprint": cfg.fingerprint}),
        None,
    )?;
    if cfg.relay && !v["relay_online"].is_boolean() {
        return Err(AppError::new(
            "unsupported",
            "upgrade the hub before enabling relay",
        ));
    }
    Ok(())
}

/// 按证书指纹查询地址；hub 没有记录时返回 None。
pub fn lookup(cfg: &HubConfig, fingerprint: &str) -> Result<Option<Found>> {
    let body = json!({"fingerprint": fingerprint});
    let v = call(cfg, "/v1/hub/lookup", &body, None)?;
    let relay_online = v["relay_online"] == true;
    if v["found"] != true && !relay_online {
        return Ok(None);
    }
    Ok(Some(Found {
        relay_online,
        addrs: v["addrs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a.as_str().map(str::to_string))
            .take(MAX_ADDRS + 1)
            .collect(),
        seen_secs: v["seen_secs"].as_u64().unwrap_or(0),
    }))
}

/// 上报本机地址（用本机证书证明身份）。
pub fn report(home: &Path, cfg: &HubConfig, name: &str, addrs: &[String]) -> Result<()> {
    let body = json!({"name": name, "addrs": addrs});
    call(cfg, "/v1/hub/report", &body, Some(tls::identity(home)?)).map(|_| ())
}

/// `95` → `1m ago`，用于提示对端最近一次上报的时间。
pub fn ago(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s ago"),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86_399 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86_400),
    }
}

/// 本机要上报的地址：`advertise` 优先；否则按监听地址推导，监听全部网卡时取真实网卡的地址。
/// 只监听回环地址时没有可上报的。
fn advertised(cfg: &HubConfig, listen: &str) -> Vec<String> {
    let Some((host, port)) = listen
        .rsplit_once(':')
        .and_then(|(h, p)| Some((h, p.parse::<u16>().ok()?)))
    else {
        return Vec::new();
    };
    let mut addrs: Vec<String> = if !cfg.advertise.is_empty() {
        cfg.advertise
            .iter()
            .map(|a| with_default_port(a, port))
            .collect()
    } else {
        match host {
            "" | "0.0.0.0" | "[::]" => {
                let (best, others) = netif::pair_ips();
                best.into_iter()
                    .chain(others)
                    .map(|ip| format!("{ip}:{port}"))
                    .collect()
            }
            "localhost" | "[::1]" => Vec::new(),
            h if h.starts_with("127.") => Vec::new(),
            _ => vec![listen.to_string()],
        }
    };
    addrs.truncate(MAX_ADDRS);
    addrs
}

/// 失败后的重试间隔：20、40、80 …… 最长 300 秒。
fn backoff(fails: u32) -> Duration {
    (TICK * 2u32.pow(fails.min(8))).min(MAX_BACKOFF)
}

/// 上报线程的状态。
#[derive(Default)]
struct Reporter {
    /// 上次成功上报的内容与时间
    sent: Option<(Job, Instant)>,
    /// 上次尝试的内容：有变化时不受失败退避限制
    tried: Option<Job>,
    fails: u32,
    next: Option<Instant>,
    bad_config: String,
}

type Job = (HubConfig, Vec<String>);

impl Reporter {
    fn tick(&mut self, home: &Path, name: &str, listen: &str) {
        let cfg = match load(home) {
            Ok(Some(c)) => c,
            Ok(None) => {
                *self = Self::default();
                return;
            }
            Err(e) => {
                if self.bad_config != e.message {
                    crate::slog!("hub: {e}");
                    self.bad_config = e.message;
                }
                return;
            }
        };
        self.bad_config.clear();
        let addrs = advertised(&cfg, listen);
        let job = (cfg, addrs);
        let changed = self.sent.as_ref().is_none_or(|(j, _)| *j != job);
        let fresh = self
            .sent
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() < REFRESH);
        if job.1.is_empty() || (!changed && fresh) {
            return;
        }
        if self.tried.as_ref() != Some(&job) {
            (self.fails, self.next) = (0, None);
        }
        if self.next.is_some_and(|t| Instant::now() < t) {
            return;
        }
        match report(home, &job.0, name, &job.1) {
            Ok(()) => {
                if changed || self.fails > 0 {
                    crate::slog!("hub {}: reported {}", job.0.addr, job.1.join(", "));
                }
                (self.fails, self.next) = (0, None);
                self.sent = Some((job.clone(), Instant::now()));
            }
            Err(e) => {
                if self.fails == 0 {
                    crate::slog!("hub report failed, will keep retrying: {e}");
                }
                self.fails = self.fails.saturating_add(1);
                self.next = Some(Instant::now() + backoff(self.fails));
            }
        }
        self.tried = Some(job);
    }
}

/// serve 的上报线程。未加入 hub 时只是定期看一眼 hub.toml，因此 `hub join` 无需重启 serve。
/// `listen` 返回当前监听地址（set-port 后会变）。
pub fn start_reporter(home: &Path, name: String, listen: impl Fn() -> String + Send + 'static) {
    let home = home.to_path_buf();
    thread::spawn(move || {
        let mut r = Reporter::default();
        loop {
            r.tick(&home, &name, &listen());
            thread::sleep(TICK);
        }
    });
}

/// 本机证书指纹；只作为调用方、没有 init 过的机器返回 None。
pub fn own_fingerprint() -> Option<String> {
    tls::local_fingerprint(&config::home_dir()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(advertise: &[&str]) -> HubConfig {
        HubConfig {
            addr: "h:1".into(),
            key: "k".into(),
            fingerprint: "f".into(),
            relay: false,
            advertise: advertise.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn advertised_addresses_follow_listen_and_override() {
        assert_eq!(advertised(&cfg(&[]), "10.0.0.5:47821"), ["10.0.0.5:47821"]);
        // 只监听回环：其他机器访问不到，不上报
        assert!(advertised(&cfg(&[]), "127.0.0.1:47821").is_empty());
        assert!(advertised(&cfg(&[]), "[::1]:47821").is_empty());
        // 端口默认跟随监听端口
        assert_eq!(
            advertised(&cfg(&["vpn.lan", "1.2.3.4:9000"]), "0.0.0.0:48000"),
            ["vpn.lan:48000", "1.2.3.4:9000"]
        );
        assert!(advertised(&cfg(&[]), "0.0.0.0:48000")
            .iter()
            .all(|a| a.ends_with(":48000") && !a.starts_with("127.")));
    }

    #[test]
    fn default_port() {
        assert_eq!(with_default_port("10.0.0.5", 1), "10.0.0.5:1");
        assert_eq!(with_default_port(" hub.lan:99 ", 1), "hub.lan:99");
        assert_eq!(with_default_port("[::1]", 7), "[::1]:7");
        assert_eq!(with_default_port("[::1]:8", 7), "[::1]:8");
    }

    #[test]
    fn retry_interval_is_bounded() {
        assert_eq!(backoff(1), Duration::from_secs(20));
        assert_eq!(backoff(2), Duration::from_secs(40));
        assert_eq!(backoff(u32::MAX), MAX_BACKOFF);
    }
}
