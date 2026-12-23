//! 在线升级：从 GitHub releases 查询最新版本、下载并校验对应平台的二进制，
//! 以及每天最多一次（后台进程、不拖慢当前命令）的新版本提醒。
//!
//! 最新版本取自 `releases/latest` 的 302 跳转（不走 API，没有匿名限流）；
//! 资产名由 release 工作流固定，下载后用同名 `.sha256` 校验。

use crate::error::{AppError, Result};
use crate::{config, http, platform, util};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Cursor, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const REPO: &str = "Fracizz/agent-cli-x";
/// 设为非空即关闭新版本提醒（以及它的后台检查）。
pub const NO_CHECK_ENV: &str = "AGENT_CLI_X_NO_UPDATE_CHECK";
const CHECK_INTERVAL_SECS: u64 = 24 * 3600;
const CHECK_FILE: &str = "update-check.json";
const LATEST_TIMEOUT: Duration = Duration::from_secs(15);
/// 下载发布包的总时长上限（约 50KB/s 以下的 15MB 包会超时）。
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
/// 连续这么久收不到任何数据即判定下载卡住（也是单次 socket 读超时）。
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// 慢速下载时 stderr 进度行的间隔。
const PROGRESS_EVERY: Duration = Duration::from_secs(60);
const MAX_ARCHIVE: u64 = 128 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
/// 下载缓存目录里超过这么多天没动过的版本会被清理。
const DOWNLOAD_KEEP_DAYS: u64 = 30;

// ---------- 版本比较 ----------

/// 解析 `0.0.21` / `v0.0.21`；带预发布后缀（`-beta.1`）或其他格式返回 None。
fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let mut it = s.strip_prefix('v').unwrap_or(s).split('.');
    let v = (
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
        it.next()?.parse().ok()?,
    );
    it.next().is_none().then_some(v)
}

/// `latest` 是否比 `current` 新。两边任一不是稳定版格式时按“不新”处理。
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

// ---------- HTTPS 客户端 ----------

struct Url {
    host: String,
    port: u16,
    path: String,
}

fn parse_url(url: &str) -> Result<Url> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| AppError::bad_request(format!("only https URLs are supported: {url}")))?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().unwrap_or(443)),
        None => (authority, 443),
    };
    if host.is_empty() {
        return Err(AppError::bad_request(format!("invalid URL: {url}")));
    }
    Ok(Url {
        host: host.to_string(),
        port,
        path: path.to_string(),
    })
}

/// `HTTPS_PROXY` / `ALL_PROXY`（`http://[user:pass@]host:port` 形式的 CONNECT 代理）。
/// `agent-cli-x proxy <peer> -- agent-cli-x upgrade ...` 设置的就是带口令的这种。
/// 返回 (host:port, Proxy-Authorization 值)。
fn proxy_addr() -> Result<Option<(String, Option<String>)>> {
    let raw = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()));
    let Some(raw) = raw else { return Ok(None) };
    let raw = raw.trim();
    let addr = match raw.split_once("://") {
        Some(("http", rest)) => rest,
        Some((scheme, _)) => {
            return Err(AppError::bad_request(format!(
                "unsupported proxy scheme `{scheme}` in HTTPS_PROXY; only http://host:port is supported"
            )))
        }
        None => raw,
    };
    let addr = addr.trim_end_matches('/');
    Ok(Some(match addr.rsplit_once('@') {
        Some((cred, host)) => (
            host.to_string(),
            Some(format!("Basic {}", util::base64(cred.as_bytes()))),
        ),
        None => (addr.to_string(), None),
    }))
}

fn tcp_connect(addr: &str, timeout: Duration) -> Result<TcpStream> {
    let target = addr
        .to_socket_addrs()
        .map_err(|e| AppError::connect(format!("cannot resolve {addr}: {e}")))?
        .collect::<Vec<_>>();
    let mut last = None;
    for a in target {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    Err(AppError::connect(format!(
        "cannot connect to {addr}: {}",
        last.map(|e| e.to_string())
            .unwrap_or_else(|| "no address".into())
    )))
}

fn tls_config() -> Result<Arc<ClientConfig>> {
    static CFG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(c) = CFG.get() {
        return Ok(c.clone());
    }
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = ClientConfig::builder_with_provider(crate::tls::provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| AppError::internal(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(CFG.get_or_init(|| Arc::new(cfg)).clone())
}

/// 建立到 `u.host` 的 TLS 连接（有代理则先 CONNECT）。
fn open(u: &Url, timeout: Duration) -> Result<StreamOwned<ClientConnection, TcpStream>> {
    let tcp = match proxy_addr()? {
        Some((proxy, auth)) => {
            let tcp = tcp_connect(&proxy, timeout)?;
            tcp.set_read_timeout(Some(timeout))?;
            tcp.set_write_timeout(Some(timeout))?;
            let target = format!("{}:{}", u.host, u.port);
            let auth = auth
                .map(|a| format!("Proxy-Authorization: {a}\r\n"))
                .unwrap_or_default();
            (&tcp).write_all(
                format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{auth}\r\n").as_bytes(),
            )?;
            // 代理在 TLS 握手前不会再发数据，BufReader 不会吞掉握手字节
            let head = http::read_response_head(&mut BufReader::new(&tcp))?;
            if head.status != 200 {
                return Err(AppError::connect(format!(
                    "proxy {proxy} refused CONNECT {target}: HTTP {}",
                    head.status
                )));
            }
            tcp
        }
        None => tcp_connect(&format!("{}:{}", u.host, u.port), timeout)?,
    };
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    let name = ServerName::try_from(u.host.clone())
        .map_err(|e| AppError::bad_request(format!("invalid host {}: {e}", u.host)))?;
    let conn = ClientConnection::new(tls_config()?, name)
        .map_err(|e| AppError::connect(format!("TLS error: {e}")))?;
    Ok(StreamOwned::new(conn, tcp))
}

struct Response {
    status: u16,
    location: Option<String>,
    body: Vec<u8>,
}

/// 响应体读取：整个请求不超过 `deadline`；socket 读超时（STALL_TIMEOUT）表示卡住。
/// `progress` 时下载超过 PROGRESS_EVERY 仍未完成，每隔这么久在 stderr 报一次进度。
struct Body<R> {
    inner: R,
    deadline: Instant,
    started: Instant,
    got: u64,
    total: Option<u64>,
    progress: bool,
    last_report: Instant,
}

impl<R: Read> Read for Body<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if Instant::now() > self.deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "deadline",
            ));
        }
        let n = self.inner.read(buf)?;
        self.got += n as u64;
        if self.progress && self.last_report.elapsed() >= PROGRESS_EVERY {
            self.last_report = Instant::now();
            eprintln!("[agent-cli-x: downloaded {}]", self.status());
        }
        Ok(n)
    }
}

impl<R> Body<R> {
    /// `3.1MB of 15.6MB, 105KB/s`
    fn status(&self) -> String {
        let secs = self.started.elapsed().as_secs_f64().max(0.001);
        let of = self
            .total
            .map(|t| format!(" of {}", human(t)))
            .unwrap_or_default();
        format!(
            "{}{of}, {}/s",
            human(self.got),
            human((self.got as f64 / secs) as u64)
        )
    }

    /// 读响应体出错时的说明：超过总时长、卡住或其他 I/O 错误。
    fn error(&self, e: std::io::Error, limit: Duration) -> AppError {
        let timed_out = matches!(
            e.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        );
        if !timed_out {
            return AppError::io(format!("download failed after {}: {e}", self.status()));
        }
        let why = if Instant::now() > self.deadline {
            format!("too slow: {} in {}s", self.status(), limit.as_secs())
        } else {
            format!(
                "stalled: no data for {}s after {}",
                STALL_TIMEOUT.as_secs(),
                self.status()
            )
        };
        AppError::new("timeout", format!("download {why}"))
    }
}

fn human(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1}MB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{}KB", n >> 10),
        n => format!("{n}B"),
    }
}

/// 读到 EOF；对端不发 close_notify 就关连接时（UnexpectedEof）视为正常结束。
fn read_to_end_lenient<R: Read>(r: &mut R, out: &mut Vec<u8>) -> std::io::Result<()> {
    match r.read_to_end(out) {
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(()),
        other => other.map(|_| ()),
    }
}

/// 总时长由底层 `Body` 控制。
fn read_chunked<R: BufRead>(r: &mut R, max: u64) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut line = String::new();
        r.read_line(&mut line)?;
        let invalid = |m: String| std::io::Error::new(std::io::ErrorKind::InvalidData, m);
        let size = u64::from_str_radix(line.trim().split(';').next().unwrap_or(""), 16)
            .map_err(|_| invalid(format!("invalid chunk size: {}", line.trim())))?;
        if size == 0 {
            return Ok(out);
        }
        if out.len() as u64 + size > max {
            return Err(invalid(format!("response larger than {max} bytes")));
        }
        let start = out.len();
        out.resize(start + size as usize, 0);
        r.read_exact(&mut out[start..])?;
        let mut crlf = [0u8; 2];
        r.read_exact(&mut crlf)?;
    }
}

/// 发一次 GET，不跟随重定向。3xx 只返回 Location，不读响应体。
/// 整个请求不超过 `timeout`，连续 STALL_TIMEOUT 收不到数据即失败；`progress` 见 `Body`。
fn get_once(url: &str, max_body: u64, timeout: Duration, progress: bool) -> Result<Response> {
    let started = Instant::now();
    let u = parse_url(url)?;
    let s = open(&u, timeout.min(STALL_TIMEOUT))?;
    let mut s = Body {
        inner: s,
        deadline: started + timeout,
        started,
        got: 0,
        total: None,
        progress,
        last_report: started,
    };
    s.inner.write_all(
        format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: agent-cli-x/{}\r\nAccept: */*\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
            u.path,
            u.host,
            http::VERSION
        )
        .as_bytes(),
    )?;
    s.inner.flush()?;
    let mut r = BufReader::new(s);
    let head = http::read_response_head(&mut r)?;
    let location = head.header("location").map(str::to_string);
    if (300..400).contains(&head.status) {
        return Ok(Response {
            status: head.status,
            location,
            body: Vec::new(),
        });
    }
    let chunked = head
        .header("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let len = head
        .header("content-length")
        .and_then(|v| v.trim().parse::<u64>().ok());
    let too_big = || AppError::bad_request(format!("response larger than {max_body} bytes"));
    if len.is_some_and(|n| n > max_body) {
        return Err(too_big());
    }
    // 进度只算响应体
    let buffered = r.buffer().len() as u64;
    r.get_mut().got = buffered;
    r.get_mut().total = len;
    let read = (|| -> std::io::Result<Vec<u8>> {
        if chunked {
            return read_chunked(&mut r, max_body);
        }
        if let Some(n) = len {
            let mut b = vec![0u8; n as usize];
            r.read_exact(&mut b)?;
            return Ok(b);
        }
        let mut b = Vec::new();
        read_to_end_lenient(&mut r.by_ref().take(max_body + 1), &mut b)?;
        Ok(b)
    })();
    let body = match read {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            return Err(AppError::bad_request(e.to_string()))
        }
        Err(e) => return Err(r.get_ref().error(e, timeout)),
    };
    if body.len() as u64 > max_body {
        return Err(too_big());
    }
    Ok(Response {
        status: head.status,
        location,
        body,
    })
}

/// GET 并跟随重定向（至多 5 次，只跟 https），要求最终 200。整个过程不超过 `timeout`。
/// 出错信息只带原始地址（跳转后的签名地址很长，没有信息量）。
fn get(url: &str, max_body: u64, timeout: Duration, progress: bool) -> Result<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut cur = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(AppError::new(
                "timeout",
                format!("{url}: download timed out"),
            ));
        }
        let r = get_once(&cur, max_body, left, progress)
            .map_err(|e| AppError::new(&e.code, format!("{url}: {}", e.message)))?;
        if (300..400).contains(&r.status) {
            let loc = r
                .location
                .ok_or_else(|| AppError::internal(format!("{cur}: redirect without Location")))?;
            cur = if loc.starts_with('/') {
                let u = parse_url(&cur)?;
                format!("https://{}{loc}", u.host)
            } else {
                loc
            };
            continue;
        }
        if r.status != 200 {
            return Err(AppError::not_found(format!(
                "{url}: HTTP {} (is the release published with this platform's asset?)",
                r.status
            )));
        }
        return Ok(r.body);
    }
    Err(AppError::internal(format!("{url}: too many redirects")))
}

// ---------- 最新版本 / 下载 ----------

/// 查询最新稳定版（如 `0.0.22`）。同一进程内只查一次。
pub fn latest_version() -> Result<String> {
    static LATEST: OnceLock<String> = OnceLock::new();
    if let Some(v) = LATEST.get() {
        return Ok(v.clone());
    }
    let url = format!("https://github.com/{REPO}/releases/latest");
    let r = get_once(&url, 64 * 1024, LATEST_TIMEOUT, false)?;
    let tag = r
        .location
        .as_deref()
        .and_then(|l| l.split("/releases/tag/").nth(1))
        .map(|t| t.split(['?', '#']).next().unwrap_or(t))
        .filter(|t| parse_version(t).is_some())
        .ok_or_else(|| {
            AppError::not_found(format!(
                "cannot determine the latest release of {REPO} (HTTP {}); no stable release published yet?",
                r.status
            ))
        })?;
    let v = tag.strip_prefix('v').unwrap_or(tag).to_string();
    Ok(LATEST.get_or_init(|| v).clone())
}

/// release 工作流产出的归档名与其中二进制的文件名。
fn asset_for(tag: &str, os: &str, arch: &str) -> Result<(String, &'static str)> {
    match (os, arch) {
        ("linux", "x86_64" | "aarch64") => Ok((
            format!("agent-cli-x-{tag}-{arch}-linux-musl.tar.gz"),
            "agent-cli-x",
        )),
        ("macos", "x86_64" | "aarch64") => Ok((
            format!("agent-cli-x-{tag}-{arch}-macos.tar.gz"),
            "agent-cli-x",
        )),
        ("windows", "x86_64") => Ok((
            format!("agent-cli-x-{tag}-x86_64-windows-msvc.zip"),
            "agent-cli-x.exe",
        )),
        _ => Err(AppError::bad_request(format!(
            "no prebuilt release for {os}/{arch}; build it from source and pass --binary"
        ))),
    }
}

fn extract(archive: &[u8], bin_name: &str, zip: bool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let max = MAX_ARCHIVE;
    let bad = |e: &dyn std::fmt::Display| AppError::bad_request(format!("bad archive: {e}"));
    if zip {
        let mut z = zip::ZipArchive::new(Cursor::new(archive)).map_err(|e| bad(&e))?;
        for i in 0..z.len() {
            let f = z.by_index(i).map_err(|e| bad(&e))?;
            let is_bin = f.is_file()
                && Path::new(f.name())
                    .file_name()
                    .is_some_and(|n| n == bin_name);
            if is_bin {
                f.take(max).read_to_end(&mut out)?;
                return Ok(out);
            }
        }
    } else {
        let mut t = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        for e in t.entries().map_err(|e| bad(&e))? {
            let e = e.map_err(|e| bad(&e))?;
            let is_bin = e.header().entry_type().is_file()
                && e.path()
                    .map_err(|e| bad(&e))?
                    .file_name()
                    .is_some_and(|n| n == bin_name);
            if is_bin {
                e.take(max).read_to_end(&mut out)?;
                return Ok(out);
            }
        }
    }
    Err(AppError::bad_request(format!(
        "archive does not contain {bin_name}"
    )))
}

/// 下载 `version` 在 `os`/`arch` 上的二进制并校验 sha256，缓存在 `~/.agent-cli-x/downloads/`。
/// 已下载过的直接复用（文件只会在校验通过后才落盘）。
pub fn fetch_binary(version: &str, os: &str, arch: &str) -> Result<PathBuf> {
    let tag = format!("v{version}");
    let (asset, bin_name) = asset_for(&tag, os, arch)?;
    let root = config::home_dir().join("downloads");
    let dir = root.join(format!("{tag}-{os}-{arch}"));
    let bin = dir.join(bin_name);
    if bin.is_file() {
        return Ok(bin);
    }
    let base = format!("https://github.com/{REPO}/releases/download/{tag}/{asset}");
    eprintln!("[agent-cli-x: downloading {asset} ...]");
    let slow = |e: AppError| {
        if e.code != "timeout" {
            return e;
        }
        AppError::new(
            "timeout",
            format!(
                "{}; retry through a peer with a faster network: agent-cli-x proxy <peer> -- agent-cli-x <this command>, or download it yourself and pass --binary <file>",
                e.message
            ),
        )
    };
    let archive = get(&base, MAX_ARCHIVE, DOWNLOAD_TIMEOUT, true).map_err(slow)?;
    let sums = get(&format!("{base}.sha256"), 4096, LATEST_TIMEOUT, false).map_err(slow)?;
    let want = String::from_utf8_lossy(&sums)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let got = util::sha256_hex(&archive);
    if want.len() != 64 || want != got {
        return Err(AppError::internal(format!(
            "sha256 mismatch for {asset}: expected {want}, got {got}; not using the download"
        )));
    }
    let data = extract(&archive, bin_name, asset.ends_with(".zip"))?;
    fs::create_dir_all(&dir)?;
    util::atomic_write(&bin, &data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&bin, fs::Permissions::from_mode(0o755));
    }
    util::prune_older_than(&root, DOWNLOAD_KEEP_DAYS);
    Ok(bin)
}

// ---------- self-update ----------

/// `self-update`：把本机二进制换成 GitHub 最新版（`check_only` 时只比较版本）。
pub fn self_update(check_only: bool, json: bool) -> Result<i32> {
    let latest = latest_version()?;
    let current = http::VERSION;
    let newer = is_newer(&latest, current);
    // 顺手刷新提醒缓存
    let _ = store_check(&latest);
    let report = |updated: bool, note: &str| {
        if json {
            println!(
                "{}",
                json!({"current": current, "latest": latest, "update_available": newer, "updated": updated})
            );
        } else {
            println!("{note}");
        }
    };
    if !newer {
        report(false, &format!("already latest ({current})"));
        return Ok(0);
    }
    if check_only {
        report(
            false,
            &format!("{latest} available (local {current}); run `agent-cli-x self-update`"),
        );
        return Ok(0);
    }
    let new = fetch_binary(&latest, std::env::consts::OS, std::env::consts::ARCH)?;
    let ver = crate::server::upgrade::probe_version(&new)?;
    if ver != latest {
        return Err(AppError::internal(format!(
            "downloaded binary reports version {ver}, expected {latest}"
        )));
    }
    let exe = crate::server::upgrade::current_exe()?;
    // 先复制到目标同目录，保证 rename 在同一文件系统内
    let staged = exe.with_file_name(format!(".agent-cli-x-self-update-{}", util::random_hex(4)));
    fs::copy(&new, &staged).map_err(|e| {
        AppError::io(format!(
            "cannot stage new binary next to {}: {e}",
            exe.display()
        ))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&staged, fs::Permissions::from_mode(0o755));
    }
    if let Err(e) = crate::server::upgrade::replace(&exe, &staged) {
        let _ = fs::remove_file(&staged);
        return Err(e);
    }
    report(
        true,
        &format!(
            "updated {current} → {latest} ({}); a running local serve keeps the old version until `agent-cli-x stop` and restart",
            exe.display()
        ),
    );
    Ok(0)
}

// ---------- 每日提醒 ----------

fn check_path() -> PathBuf {
    config::home_dir().join(CHECK_FILE)
}

fn load_check() -> Value {
    fs::read_to_string(check_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

fn save_check(v: &Value) {
    let _ = util::atomic_write(&check_path(), v.to_string().as_bytes());
}

/// 记录一次成功的检查（保留已提醒过的版本）。
fn store_check(latest: &str) -> std::io::Result<()> {
    let mut v = load_check();
    if !v.is_object() {
        v = json!({});
    }
    v["checked"] = json!(util::unix_now());
    v["latest"] = json!(latest);
    util::atomic_write(&check_path(), v.to_string().as_bytes())
}

/// 隐藏命令 `update-check`：由 `remind` 在后台拉起，刷新缓存后退出，不输出任何内容。
pub fn refresh_cache() -> Result<i32> {
    if let Ok(latest) = latest_version() {
        let _ = store_check(&latest);
    }
    Ok(0)
}

/// 命令开始时调用：缓存里有未提醒过的新版本就在 stderr 提示一行；
/// 缓存超过一天则拉起后台进程刷新（当前命令不等待、不联网）。
pub fn remind() {
    if std::env::var(NO_CHECK_ENV).is_ok_and(|v| !v.is_empty()) {
        return;
    }
    // 未初始化的机器（没有 home）不写任何文件
    if !config::home_dir().is_dir() {
        return;
    }
    let mut v = load_check();
    if let Some(latest) = v["latest"].as_str().map(str::to_string) {
        if is_newer(&latest, http::VERSION) && v["notified"].as_str() != Some(latest.as_str()) {
            eprintln!(
                "[agent-cli-x: {latest} available (local {}). Update local: `agent-cli-x self-update`; peers: `agent-cli-x upgrade <peer> --latest`]",
                http::VERSION
            );
            v["notified"] = json!(latest);
            save_check(&v);
        }
    }
    let checked = v["checked"].as_u64().unwrap_or(0);
    if util::unix_now().saturating_sub(checked) < CHECK_INTERVAL_SECS {
        return;
    }
    // 先占位：并发的其他命令不再重复拉起；检查失败也要等下一个周期再试
    if !v.is_object() {
        v = json!({});
    }
    v["checked"] = json!(util::unix_now());
    save_check(&v);
    if let Ok(exe) = std::env::current_exe() {
        without_inheritable_std_handles(|| {
            let _ = platform::spawn_detached(|| {
                let mut c = Command::new(&exe);
                c.arg("update-check")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                c
            });
        });
    }
}

/// Windows 子进程默认继承父进程所有可继承句柄（含调用方给的 stdout/stderr 管道）；
/// 后台检查要联网几秒，会让等管道关闭的调用方（脚本、AI 的 shell 工具）一直阻塞。
/// 拉起前临时取消标准句柄的可继承标志，拉起后恢复。
#[cfg(windows)]
fn without_inheritable_std_handles(f: impl FnOnce()) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{
        GetHandleInformation, SetHandleInformation, HANDLE_FLAG_INHERIT,
    };
    let handles = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    let mut changed = Vec::new();
    for h in handles {
        if h.is_null() || h as isize == -1 {
            continue;
        }
        let mut flags = 0u32;
        // SAFETY: 句柄来自标准流；只读写它的继承标志
        let cleared = unsafe {
            GetHandleInformation(h, &mut flags) != 0
                && flags & HANDLE_FLAG_INHERIT != 0
                && SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0) != 0
        };
        if cleared {
            changed.push(h);
        }
    }
    f();
    for h in changed {
        unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    }
}

#[cfg(not(windows))]
fn without_inheritable_std_handles(f: impl FnOnce()) {
    // Unix：Stdio::null() 已替换 0/1/2，其余 fd 带 CLOEXEC
    f();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_order() {
        assert!(is_newer("0.0.22", "0.0.21"));
        assert!(is_newer("v0.1.0", "0.0.99"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.0.21", "0.0.21"));
        assert!(!is_newer("0.0.20", "0.0.21"));
        assert!(!is_newer("0.0.22-beta.1", "0.0.21"));
        assert!(!is_newer("garbage", "0.0.21"));
        // 数字比较而不是字符串比较
        assert!(is_newer("0.0.10", "0.0.9"));
    }

    #[test]
    fn asset_names() {
        let (a, b) = asset_for("v0.0.22", "linux", "x86_64").unwrap();
        assert_eq!(a, "agent-cli-x-v0.0.22-x86_64-linux-musl.tar.gz");
        assert_eq!(b, "agent-cli-x");
        let (a, b) = asset_for("v0.0.22", "windows", "x86_64").unwrap();
        assert_eq!(a, "agent-cli-x-v0.0.22-x86_64-windows-msvc.zip");
        assert_eq!(b, "agent-cli-x.exe");
        let (a, _) = asset_for("v0.0.23", "linux", "aarch64").unwrap();
        assert_eq!(a, "agent-cli-x-v0.0.23-aarch64-linux-musl.tar.gz");
        let (a, _) = asset_for("v0.0.27", "macos", "aarch64").unwrap();
        assert_eq!(a, "agent-cli-x-v0.0.27-aarch64-macos.tar.gz");
        assert!(asset_for("v0.0.22", "windows", "aarch64").is_err());
    }

    #[test]
    fn url_parsing() {
        let u = parse_url("https://github.com/a/b/releases/latest").unwrap();
        assert_eq!(
            (u.host.as_str(), u.port, u.path.as_str()),
            ("github.com", 443, "/a/b/releases/latest")
        );
        let u = parse_url("https://example.com:8443").unwrap();
        assert_eq!(
            (u.host.as_str(), u.port, u.path.as_str()),
            ("example.com", 8443, "/")
        );
        assert!(parse_url("http://github.com/").is_err());
    }

    #[test]
    fn proxy_env_parsing() {
        // 环境变量是进程级的，放在同一个测试里顺序检查
        for k in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
            std::env::remove_var(k);
        }
        assert_eq!(proxy_addr().unwrap(), None);
        std::env::set_var("HTTPS_PROXY", "http://acx:s3cret@127.0.0.1:5000/");
        let (addr, auth) = proxy_addr().unwrap().unwrap();
        assert_eq!(addr, "127.0.0.1:5000");
        assert_eq!(
            auth.unwrap(),
            format!("Basic {}", util::base64(b"acx:s3cret"))
        );
        std::env::set_var("HTTPS_PROXY", "127.0.0.1:8080");
        assert_eq!(proxy_addr().unwrap(), Some(("127.0.0.1:8080".into(), None)));
        std::env::set_var("HTTPS_PROXY", "socks5://127.0.0.1:1080");
        assert!(proxy_addr().is_err());
        std::env::remove_var("HTTPS_PROXY");
    }

    #[test]
    fn chunked_body() {
        let mut r = Cursor::new(b"4\r\nabcd\r\n3;x=y\r\nefg\r\n0\r\n\r\n".to_vec());
        let body = read_chunked(&mut r, 100).unwrap();
        assert_eq!(body, b"abcdefg");
        let mut r = Cursor::new(b"10\r\n0123456789abcdef\r\n0\r\n\r\n".to_vec());
        assert!(read_chunked(&mut r, 8).is_err());
    }

    /// 每次只给 1 字节、间隔 20ms 的慢速源。
    struct Trickle;
    impl Read for Trickle {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(Duration::from_millis(20));
            buf[0] = b'x';
            Ok(1)
        }
    }

    fn body<R>(inner: R, limit: Duration) -> Body<R> {
        let now = Instant::now();
        Body {
            inner,
            deadline: now + limit,
            started: now,
            got: 0,
            total: Some(15 << 20),
            progress: false,
            last_report: now,
        }
    }

    #[test]
    fn slow_download_hits_the_total_deadline() {
        // 一直有数据但太慢：总时长到了就失败，而不是无限等下去
        let limit = Duration::from_millis(150);
        let mut b = body(Trickle, limit);
        let mut out = Vec::new();
        let e = b.read_to_end(&mut out).unwrap_err();
        let e = b.error(e, limit);
        assert_eq!(e.code, "timeout");
        assert!(
            e.message.starts_with("download too slow: "),
            "{}",
            e.message
        );
        assert!(e.message.contains(" of 15.0MB"), "{}", e.message);
    }

    #[test]
    fn stalled_download_is_reported_as_stalled() {
        struct Stuck;
        impl Read for Stuck {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::WouldBlock.into())
            }
        }
        let mut b = body(Stuck, Duration::from_secs(60));
        let e = b.read(&mut [0u8; 8]).unwrap_err();
        let e = b.error(e, Duration::from_secs(60));
        assert_eq!(e.code, "timeout");
        assert!(
            e.message
                .starts_with("download stalled: no data for 30s after 0B of 15.0MB"),
            "{}",
            e.message
        );
        let e = b.error(
            std::io::ErrorKind::ConnectionReset.into(),
            Duration::from_secs(60),
        );
        assert_eq!(e.code, "io");
    }

    #[test]
    fn extract_tar_gz_and_zip() {
        // tar.gz
        let mut tar_buf = Vec::new();
        {
            let mut b = tar::Builder::new(&mut tar_buf);
            let data = b"binary-bytes";
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, "agent-cli-x", &data[..]).unwrap();
            b.finish().unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&tar_buf).unwrap();
        let gz = gz.finish().unwrap();
        assert_eq!(extract(&gz, "agent-cli-x", false).unwrap(), b"binary-bytes");
        assert!(extract(&gz, "other", false).is_err());
        // zip
        let mut zbuf = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut zbuf);
            w.start_file("agent-cli-x.exe", zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(b"exe-bytes").unwrap();
            w.finish().unwrap();
        }
        assert_eq!(
            extract(&zbuf.into_inner(), "agent-cli-x.exe", true).unwrap(),
            b"exe-bytes"
        );
    }

    /// 联网验证：`cargo test --bin agent-cli-x update::tests::network -- --ignored`
    #[test]
    #[ignore]
    fn network_latest_and_download() {
        let home = std::env::temp_dir().join(format!("acx-update-{}", util::random_hex(4)));
        std::env::set_var("AGENT_CLI_X_HOME", &home);
        let v = latest_version().unwrap();
        assert!(parse_version(&v).is_some(), "{v}");
        for (os, arch) in [("windows", "x86_64"), ("linux", "x86_64")] {
            let bin = fetch_binary(&v, os, arch).unwrap();
            assert!(fs::metadata(&bin).unwrap().len() > 100_000);
            // 第二次命中缓存
            assert_eq!(fetch_binary(&v, os, arch).unwrap(), bin);
        }
        if cfg!(windows) {
            let bin = fetch_binary(&v, "windows", "x86_64").unwrap();
            assert_eq!(crate::server::upgrade::probe_version(&bin).unwrap(), v);
        }
        let _ = fs::remove_dir_all(home);
    }
}
