//! 服务端：TLS 监听，每个连接一个线程、一个请求。

pub(crate) mod actions;
mod admin;
pub mod audit;
mod auth;
pub mod background;
mod backup;
mod desktop;
mod exec;
mod execenv;
mod fs;
mod jobs;
pub mod log;
mod netproxy;
mod recycle;
mod restricted;
pub mod sandbox;
pub mod transfer;
pub mod upgrade;
mod warm;
pub mod workspace;

use crate::config::{self, Config};
use crate::error::{AppError, Result};
use crate::{firewall, http, hub, platform, tls, util};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::{json, Value};
use std::io::{BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use workspace::Workspaces;

const MAX_CONNECTIONS: usize = 64;
/// 拒绝请求后仅清空在途 TCP 数据；总时限固定，不能被持续发送拖长。
const REJECT_DRAIN: Duration = Duration::from_secs(2);
/// 检查授权码是否全部到期的间隔（只比较文件修改时间，开销可忽略）。
const CODE_WATCH: Duration = Duration::from_secs(5);

/// 本版本服务端支持的可选能力，客户端据此决定是否使用新接口（info 返回）。
/// - put_stream：put 接受长度未知的帧流（cp 在两个对端之间直接中转）
/// - purge：按 op_id 彻底清除回收站条目与备份
/// - restart / set_port：`/v1/restart` 与 `/v1/port`
/// - workspace：`/v1/workspace` 远程登记 / 删除工作区
/// - net_proxy：`/v1/connect` 经本机访问网络（还需 policy.net_proxy = true）
/// - exec_stdin：`/v1/exec/stdin` 带标准输入执行命令
/// - forward：`/v1/forward` 转发本机回环端口（还需 policy.port_forward = true）
/// - sync：`/v1/fs/sync` 比较清单，put 支持 `into` 与删除帧
pub const FEATURES: &[&str] = &[
    "put_stream",
    "purge",
    "restart",
    "set_port",
    "workspace",
    "net_proxy",
    "fetch",
    "exec_stdin",
    "forward",
    "sync",
    #[cfg(windows)]
    "desktop_capture",
];

pub struct State {
    pub cfg: Config,
    pub ws: Arc<Workspaces>,
    pub home: PathBuf,
    pub audit: audit::Audit,
    pub jobs: jobs::Jobs,
    pub warm: Arc<warm::WarmPool>,
    pub execenv: Arc<execenv::ExecEnv>,
    pub auth: auth::Auth,
    /// 本进程启动时间（info 返回，供 upgrade 判断服务是否已重启）。
    pub started: String,
    /// config.toml 有误、已回退到 last-good 运行时的错误信息（info 返回）。
    pub config_error: Option<String>,
    tls: Arc<ServerConfig>,
    net: admin::Net,
    active: Arc<AtomicUsize>,
}

type Conn = BufReader<StreamOwned<ServerConnection, TcpStream>>;

pub struct Ctx {
    pub st: Arc<State>,
    pub ws: Arc<Workspaces>,
    pub restricted: Option<config::RestrictedProfile>,
    job_owner: Option<String>,
    pub(crate) permit: Option<crate::policy::Permit>,
    writable: bool,
    network: bool,
    // One context per request. Diagnostics never enter the response error.
    diagnostic: std::sync::OnceLock<restricted::Diagnostic>,
    pub ip: String,
    /// 通过鉴权的 token 名称（默认 token 为 `default`）。
    pub caller: String,
    /// 该调用方被禁止借道（`token add --no-relay`）：exec 子进程会带上标记环境变量。
    pub no_relay: bool,
    /// 本次连接到达的本机端口（换端口时确认请求必须来自新端口）。
    pub local_port: u16,
    /// 连接来自本机（回环地址，或源地址与本机监听地址相同）；stop 只接受本机请求。
    pub same_host: bool,
    relayed: bool,
}

impl Ctx {
    fn record_denial(&self, diagnostic: restricted::Diagnostic) -> AppError {
        let error = diagnostic.error();
        let _ = self.diagnostic.set(diagnostic);
        error
    }

    fn audit_detail(&self, mut detail: Value) -> Value {
        if let Some(diagnostic) = self.diagnostic.get() {
            detail["diagnostic"] = json!(diagnostic);
        }
        detail
    }

    fn recovery_hint(&self, v: &mut Value) {
        if self.restricted.is_some() && v["op_id"].is_string() {
            v["can_rollback"] = json!(false);
        }
    }

    fn operation_id(&self) -> String {
        if self.restricted.is_some() {
            util::random_hex(12)
        } else {
            format!("{}-{}", util::compact_ts(), util::random_hex(3))
        }
    }

    fn audit_command<'a>(&self, cmd: &'a str) -> &'a str {
        if self.restricted.is_some() {
            "[restricted]"
        } else {
            cmd
        }
    }
}

/// 启动服务端。`wait_port_secs > 0` 时端口被占用会重试这么久（升级后新进程等待旧进程退出）。
/// 后台任务执行进程入口（`agent-cli-x job-run <目录>`，由 serve 启动）。
pub fn job_run(dir: &Path) -> Result<i32> {
    jobs::run(dir)
}

pub fn serve(home: &Path, wait_port_secs: u64, background_child: bool) -> Result<()> {
    log::init(home);
    let r = serve_inner(home, wait_port_secs, background_child);
    if let Err(e) = &r {
        crate::slog!("serve exited: {e}");
        if background_child {
            let _ = background::notify(Err(e.clone()));
        }
    }
    r
}

/// 启动时检查一次入站防火墙：缺规则且有管理员 / root 权限就加上（规则长期有效，之后启动不再变动），
/// 否则在日志里提示一次；后台模式下由启动它的终端再打印一次。返回（状态名，提示）。
fn startup_firewall(home: &Path, listener: &TcpListener) -> Option<(&'static str, Option<String>)> {
    let addr = listener.local_addr().ok()?;
    let off = std::env::var(firewall::ENV).is_ok_and(|v| v.eq_ignore_ascii_case("off"));
    if off || addr.ip().is_loopback() {
        return None;
    }
    let port = addr.port();
    let st = firewall::ensure(home, port);
    let hint = st.needs_action().then(|| {
        format!(
            "{}; other machines may not connect yet. Run once: {}",
            firewall::describe(st, port),
            firewall::open_cmd(port)
        )
    });
    if st == firewall::Status::Added {
        crate::slog!("  firewall: {}", firewall::added_msg(port));
    } else if let Some(h) = &hint {
        crate::slog!("  firewall: {h}");
    }
    Some((st.name(), hint))
}

fn bind(listen: &str, wait_secs: u64) -> Result<TcpListener> {
    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    loop {
        match TcpListener::bind(listen) {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(200));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                return Err(AppError::io(format!(
                    "listen on {listen} failed: port in use. An agent-cli-x serve may already be running (e.g. the autostart one); check with `agent-cli-x doctor`, or change listen in config.toml"
                )))
            }
            Err(e) => return Err(AppError::io(format!("listen on {listen} failed: {e}"))),
        }
    }
}

/// 读取并完整校验一份配置文件（与启动时相同的检查）。
fn load_full(home: &Path, path: &Path) -> Result<(Config, Workspaces)> {
    let cfg = config::load_config_file(path)?;
    let ws = Workspaces::new(&cfg, home)?;
    Ok((cfg, ws))
}

/// `serve --check`：校验 config.toml 与证书，返回监听地址。
pub fn check(home: &Path) -> Result<String> {
    let (cfg, ws) = load_full(home, &config::config_path(home))?;
    for name in cfg.policy.sandboxes.keys() {
        sandbox::check(&cfg, &ws, home, name)?;
    }
    tls::server_config(home)?;
    Ok(cfg.listen)
}

/// 加载配置；config.toml 有误但存在 last-good 时回退运行（返回原错误信息），避免机器失联。
fn load_or_fallback(home: &Path) -> Result<(Config, Workspaces, Option<String>)> {
    let cfg_path = config::config_path(home);
    match load_full(home, &cfg_path) {
        Ok((cfg, ws)) => {
            config::save_last_good(home);
            Ok((cfg, ws, None))
        }
        Err(e) => {
            let lg = config::last_good_path(home);
            // 配置文件不存在（未 init 或被删除）不回退
            if !cfg_path.exists() || !lg.exists() {
                return Err(e);
            }
            let Ok((cfg, ws)) = load_full(home, &lg) else {
                return Err(e);
            };
            crate::slog!(
                "warning: {}; fell back to last good config {}. Fix and restart serve (from another machine: `agent-cli-x restart <this-peer>`)",
                e.message,
                lg.display()
            );
            Ok((cfg, ws, Some(e.message)))
        }
    }
}

fn serve_inner(home: &Path, wait_port_secs: u64, background_child: bool) -> Result<()> {
    // config.toml 有误时这里会失败，交给 load_or_fallback 处理
    let _ = config::ensure_node_id(home);
    let (cfg, ws, config_error) = load_or_fallback(home)?;
    let (tls_cfg, fp) = tls::server_config(home)?;
    upgrade::cleanup_leftovers();
    let listener = bind(&cfg.listen, wait_port_secs)?;
    // 清理过期备份可能较慢，放到后台，不拖慢重新上线
    let backup_dir = home.join("backup");
    thread::spawn(move || util::prune_older_than(&backup_dir, backup::RETAIN_DAYS));
    let auth = auth::Auth::new(home, &cfg.token);

    crate::slog!(
        "agent-cli-x {} serving (pid {})",
        http::VERSION,
        std::process::id()
    );
    crate::slog!(
        "  machine: {} ({})",
        cfg.node_name(),
        cfg.node_id.as_deref().unwrap_or("-")
    );
    crate::slog!("  listen: {}", cfg.listen);
    crate::slog!("  fingerprint: {fp}");
    let shell = platform::default_shell();
    let mem_gb = platform::total_memory_gb();
    let configured = cfg.policy.prewarm_shells;
    let warm = warm::WarmPool::new(
        shell,
        config::resolve_prewarm(configured, mem_gb),
        cfg.policy.prewarm_idle_secs,
    );
    crate::slog!("  shell:  {}", shell.name());
    if warm.size() > 0 {
        let mem = mem_gb.map_or("memory unknown".to_string(), |g| format!("memory {g} GB"));
        let how = match configured {
            None => format!("auto, {mem}"),
            Some(n) if n > warm.size() => format!("configured {n}, exceeds {mem}, capped"),
            Some(_) => "policy.prewarm_shells".to_string(),
        };
        let idle = match cfg.policy.prewarm_idle_secs {
            0 => "kept".to_string(),
            n => format!("released after {n}s idle"),
        };
        crate::slog!(
            "  warm: {} idle {} ({how}; {idle})",
            warm.size(),
            shell.name()
        );
    }
    let execenv = execenv::ExecEnv::new(&cfg.policy, home);
    if let Some(line) = execenv.describe() {
        crate::slog!("  {line}");
    }
    if shell == platform::Shell::PowerShell {
        crate::slog!("  note: pwsh not found, using Windows PowerShell 5.1 (cold start ~2 s); installing PowerShell 7 speeds up exec noticeably");
    }
    if ws.is_auto() {
        crate::slog!(
            "  note: no workspace configured; using the user's home dir as workspace `{}`. Add others: agent-cli-x workspace add <name> <dir> (or remotely: workspace add <peer> <name> <dir>)",
            workspace::AUTO_WORKSPACE
        );
    } else if ws.is_empty() {
        crate::slog!(
            "  warning: no workspace configured, peers cannot access files or run commands. Add one: agent-cli-x workspace add <name> <dir> --default"
        );
    }
    for (n, p) in ws.list() {
        crate::slog!("  workspace: {n} = {}", p.display());
    }
    crate::slog!(
        "  token: default token + {} caller tokens",
        auth.named_count()
    );
    crate::slog!("  log: {}", log::dir(home).display());
    crate::slog!(
        "  denylist: {} denied paths, {} path policy rules, {} command rules",
        ws.deny_rules().len(),
        ws.perm_rules().len(),
        cfg.policy.deny_commands.len()
    );
    let fw = startup_firewall(home, &listener);

    let listen = cfg.listen.clone();
    let st = Arc::new(State {
        audit: audit::Audit::new(home.join("audit")),
        jobs: jobs::Jobs::new(home.join("jobs")),
        warm: Arc::clone(&warm),
        execenv,
        home: home.to_path_buf(),
        auth,
        started: util::now_iso(),
        config_error,
        tls: tls_cfg,
        net: admin::Net::default(),
        cfg,
        ws: Arc::new(ws),
        active: Arc::new(AtomicUsize::new(0)),
    });
    warm.refill();
    {
        let st = Arc::clone(&st);
        thread::spawn(move || watch_code_expiry(&st));
    }
    // 监听器在独立线程上运行（换端口时会被替换），主线程只需保持进程存活
    let h = admin::spawn_accept(&st, listener, &listen)?;
    st.net.set_active(h);
    {
        let st = Arc::clone(&st);
        let target = Arc::clone(&st);
        hub::relay::start(home, move |cfg, ticket| {
            // 在反向拨号前占用普通连接名额，限制并发握手与工作线程数。
            let Some(permit) = ActiveGuard::acquire(&target.active) else {
                return;
            };
            let st = Arc::clone(&target);
            let _ = thread::Builder::new().spawn(move || {
                let _permit = permit;
                if let Ok((tcp, source)) = hub::relay::accept(&st.home, &cfg, &ticket) {
                    handle_conn(st, tcp, Some(source));
                }
            });
        });
        hub::start_reporter(home, st.cfg.node_name(), move || st.net.listen());
    }
    if background_child {
        let mut ready = json!({"pid": std::process::id()});
        if let Some(fw) = fw {
            ready["firewall"] = json!(fw.0);
            if let Some(hint) = fw.1 {
                ready["firewall_hint"] = json!(hint);
            }
        }
        background::notify(Ok(ready))?;
    }
    st.audit.maintain(st.cfg.policy.audit_retention_days)
}

/// 临时授权到期自动停止：本进程运行期间出现过有效授权码，之后全部到期，且 tokens.toml 中没有长期 token
/// （默认 token 不计）时，serve 以退出码 0 退出，不再对外开放，服务管理器也不会再拉起。
/// 到期前续期（`token rotate`）或签发长期 token 即不停止。
fn watch_code_expiry(st: &State) {
    let mut seen_valid = false;
    loop {
        thread::sleep(CODE_WATCH);
        let c = st.auth.codes(util::unix_now());
        seen_valid |= c.valid > 0;
        if should_stop_on_expiry(seen_valid, &c) {
            crate::slog!(
                "authorization code(s) {} expired and no permanent caller token exists; stopping. To grant access again: agent-cli-x token rotate <name> (or token add <name> --code), then agent-cli-x serve",
                c.expired.join(", ")
            );
            st.audit.log(
                "",
                "",
                "code_expired_stop",
                true,
                json!({"codes": c.expired}),
            );
            std::process::exit(0);
        }
    }
}

fn should_stop_on_expiry(seen_valid: bool, c: &auth::Codes) -> bool {
    seen_valid && c.valid == 0 && !c.expired.is_empty() && c.permanent == 0
}

/// 许可在创建连接线程前获取，包含握手、鉴权及请求处理的整个生命周期。
struct ActiveGuard(Arc<AtomicUsize>);
impl ActiveGuard {
    fn acquire(active: &Arc<AtomicUsize>) -> Option<Self> {
        let mut count = active.load(Ordering::SeqCst);
        loop {
            if count >= MAX_CONNECTIONS {
                return None;
            }
            match active.compare_exchange_weak(count, count + 1, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return Some(Self(Arc::clone(active))),
                Err(current) => count = current,
            }
        }
    }
}
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 过载时直接关闭 TCP，不为尚未鉴权的连接再创建线程或进行 TLS 握手。
fn spawn_connection(st: &Arc<State>, tcp: TcpStream) {
    let Some(permit) = ActiveGuard::acquire(&st.active) else {
        return;
    };
    let st = Arc::clone(st);
    // spawn 失败会销毁闭包，释放 permit 与 socket；不会 panic 中止整个服务。
    if let Err(e) = thread::Builder::new().spawn(move || {
        let _permit = permit;
        handle_conn(st, tcp, None);
    }) {
        crate::slog!("failed to start connection worker: {e}");
    }
}

fn handle_conn(st: Arc<State>, tcp: TcpStream, relay_source: Option<String>) {
    let ip = tcp
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_default();
    let local_port = tcp.local_addr().map(|a| a.port()).unwrap_or_default();
    let same_host = match (tcp.peer_addr(), tcp.local_addr()) {
        (Ok(p), Ok(l)) => p.ip().is_loopback() || p.ip() == l.ip(),
        _ => false,
    };
    // 即使 Hub 与 serve 同机，中继连接也不能 stop 或确认新监听端口。
    let relayed = relay_source.is_some();
    let (ip, local_port, same_host) = if let Some(source) = relay_source {
        (format!("hub:{source}"), 0, false)
    } else {
        (ip, local_port, same_host)
    };
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(120)));
    let _ = tcp.set_nodelay(true);
    let Ok(conn) = ServerConnection::new(Arc::clone(&st.tls)) else {
        return;
    };
    let mut conn: Conn = BufReader::new(StreamOwned::new(conn, tcp));

    let max_body = (st.cfg.policy.max_write_kb as usize * 1024) * 6 + 64 * 1024;
    // 在读取或分配请求体之前鉴权；上传接口仍由处理函数流式读取。
    let req = (|| {
        let mut req = http::read_request_head(&mut conn)?;
        let caller = match authorize(&st, &req) {
            auth::Check::Ok(c) => c,
            other => {
                st.audit
                    .log(&ip, "", "auth_fail", false, json!({"path": req.path}));
                thread::sleep(Duration::from_millis(300));
                return Err(match other {
                    auth::Check::Expired(n) => AppError::auth(format!(
                        "authorization code `{n}` expired; ask the owner of this machine to run `agent-cli-x token rotate {n}` (or `token add <name> --code`) and re-run peer add"
                    )),
                    _ => AppError::auth("invalid token"),
                });
            }
        };
        let ws = if let Some(profile) = &caller.restricted {
            let check = restricted::authorize(profile, &req.path)
                .and_then(|_| {
                    if !caller.api_allowed {
                        return Err(AppError::denied("operation locked by owner"));
                    }
                    if st.cfg.policy.require_sandbox && !profile.sandbox {
                        return Err(AppError::denied(
                            "this peer requires a sandbox for restricted tokens",
                        ));
                    }
                    if profile.preset == config::RestrictionPreset::Developer && st.ws.is_auto() {
                        return Err(AppError::denied("developer workspace unavailable"));
                    }
                    if profile.sandbox {
                        if st.config_error.is_some() {
                            return Err(AppError::denied(
                                "sandbox unavailable during config fallback",
                            ));
                        }
                        sandbox::check(&st.cfg, &st.ws, &st.home, &profile.workspace)?;
                    }
                    Ok(())
                })
                .and_then(|_| st.ws.restricted(&profile.workspace));
            match check {
                Ok(view) => Arc::new(view),
                Err(e) => {
                    st.audit.log(
                        &ip,
                        &caller.name,
                        "denied",
                        false,
                        json!({"error": e.message}),
                    );
                    return Err(e);
                }
            }
        } else {
            Arc::clone(&st.ws)
        };
        if !is_streaming_upload(&req.path) {
            req.body = http::read_body(&mut conn, req.content_length, max_body)?;
            // A caller may have waited between sending headers and the body.
            if !matches!(authorize(&st,&req),auth::Check::Ok(ref current)
                if current.name==caller.name && current.api_allowed
                && match (&current.permit, &caller.permit) {
                    (Some(now), Some(then)) => now.covers(then),
                    (now, then) => now.is_none() && then.is_none(),
                }
                && current.restricted.as_ref().map(|p|(p.download,p.upload))==caller.restricted.as_ref().map(|p|(p.download,p.upload)))
            {
                return Err(AppError::denied("authorization changed during request"));
            }
        }
        Ok((req, caller, ws))
    })();
    match req {
        Err(e) => {
            let _ = http::write_error(conn.get_mut(), &e);
            if matches!(e.code.as_str(), "auth" | "policy_denied") {
                // Windows 在仍有未读上传数据时 close 会发 RST，可能丢掉已经发出的 401。
                // 先结束响应方向，再限时清空在途密文；不解析、分配或等待整个请求体。
                let stream = conn.get_mut();
                stream.conn.send_close_notify();
                let _ = stream.flush();
                let _ = stream.sock.shutdown(Shutdown::Write);
                drain_rejected(&mut stream.sock, Instant::now() + REJECT_DRAIN);
                return;
            }
        }
        Ok((req, caller, ws)) => {
            let ctx = Ctx {
                st: Arc::clone(&st),
                ip,
                caller: caller.name,
                no_relay: caller.no_relay,
                ws,
                restricted: caller.restricted,
                job_owner: caller.job_owner,
                permit: caller.permit,
                writable: caller.writable,
                network: caller.network,
                diagnostic: Default::default(),
                local_port,
                same_host,
                relayed,
            };
            // 隧道需要接管整条连接，结束时由它自己收尾
            if req.path == "/v1/connect" {
                return netproxy::serve(ctx, &req.body, conn);
            }
            if req.path == "/v1/forward" {
                return netproxy::forward(ctx, &req.body, conn);
            }
            dispatch(ctx, req, &mut conn)
        }
    }
    let s = conn.get_mut();
    s.conn.send_close_notify();
    let _ = s.flush();
}

/// 直接读取 TCP，避免 rustls 为尚未鉴权的请求体解密和累积明文。
fn drain_rejected(tcp: &mut TcpStream, deadline: Instant) {
    let mut buf = [0u8; 8192];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || tcp.set_read_timeout(Some(remaining)).is_err() {
            break;
        }
        match tcp.read(&mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

/// 请求体是大块二进制流、由处理函数边读边写的接口。
fn is_streaming_upload(path: &str) -> bool {
    matches!(path, "/v1/fs/put" | "/v1/upgrade")
}

/// 鉴权：返回调用方或失败原因。
fn authorize(st: &State, req: &http::Request) -> auth::Check {
    let got = req
        .header("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    st.auth.check(got, &req.path)
}

fn dispatch(ctx: Ctx, req: http::Request, conn: &mut Conn) {
    match req.path.as_str() {
        "/v1/fs/put" => {
            // 带 X-Agent-Cli-Stream: frames 时请求体长度未知（cp 中转），按帧读到结束帧为止
            let len = match req.header(http::STREAM_HEADER) {
                Some(v) if v.eq_ignore_ascii_case("frames") => None,
                _ => Some(req.content_length),
            };
            return transfer::put(&ctx, len, conn);
        }
        "/v1/upgrade" => return upgrade::handle(&ctx, req.content_length, conn),
        _ => {}
    }
    let w = conn.get_mut();
    let body: Value = if req.body.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&req.body) {
            Ok(v) => v,
            Err(e) => {
                let _ = http::write_error(w, &AppError::bad_request(format!("invalid JSON: {e}")));
                return;
            }
        }
    };
    let result = match req.path.as_str() {
        "/v1/action" => actions::run(&ctx, body),
        "/v1/info" => Ok(info(&ctx, &body)),
        "/v1/fetch" => {
            netproxy::fetch(&ctx, body, w);
            return;
        }
        "/v1/desktop/windows" => desktop::windows(&ctx, body),
        "/v1/desktop/screenshot" => {
            desktop::screenshot(&ctx, body, w);
            return;
        }
        // 带标准输入的请求走单独的路径：旧版本不认识它会报未知接口，而不是悄悄忽略输入
        "/v1/exec" | "/v1/exec/stdin" => {
            exec::run(&ctx, body, w);
            return;
        }
        "/v1/fs/sync" => transfer::sync_plan(&ctx, body),
        "/v1/fs/ls" => fs::ls(&ctx, body),
        "/v1/fs/read" => fs::read(&ctx, body),
        "/v1/fs/write" => fs::write(&ctx, body),
        "/v1/fs/edit" => fs::edit(&ctx, body),
        "/v1/fs/rm" => fs::rm(&ctx, body),
        "/v1/fs/grep" => fs::grep(&ctx, body),
        "/v1/fs/find" => fs::find(&ctx, body),
        "/v1/fs/get" => {
            transfer::get(&ctx, body, w);
            return;
        }
        "/v1/jobs/start" => jobs::start(&ctx, body),
        "/v1/jobs/list" => jobs::list(&ctx, body),
        "/v1/jobs/kill" => jobs::kill(&ctx, body),
        "/v1/jobs/log" => {
            jobs::log(&ctx, body, w);
            return;
        }
        "/v1/restart" => {
            admin::restart(&ctx, body, w);
            return;
        }
        "/v1/workspace" => {
            admin::workspace(&ctx, body, w);
            return;
        }
        "/v1/stop" => {
            admin::stop(&ctx, body, w);
            return;
        }
        "/v1/port" => admin::port(&ctx, body),
        "/v1/rollback" => backup::rollback(&ctx, body),
        "/v1/purge" => backup::purge(&ctx, body),
        other => Err(AppError::not_found(format!("unknown endpoint {other}"))),
    };
    if let Err(e) = &result {
        if e.code == "internal" {
            crate::slog!("{} internal error: {}", req.path, e.message);
        }
        if e.code == "policy_denied" {
            ctx.st.audit.log(
                &ctx.ip,
                &ctx.caller,
                "denied",
                false,
                ctx.audit_detail(json!({"path": req.path, "error": e.message})),
            );
        }
    }
    let result = result.map_err(|e| match &ctx.st.config_error {
        Some(ce) if ctx.st.ws.is_empty() && e.code == "policy_denied" => {
            workspace::Workspaces::none_configured(Some(ce))
        }
        _ => e,
    });
    let _ = match result {
        Ok(mut v) => {
            ctx.recovery_hint(&mut v);
            http::write_json(w, 200, &v)
        }
        Err(e) => http::write_error(w, &e),
    };
}

fn info(ctx: &Ctx, body: &Value) -> Value {
    // 来源地址取自已认证的连接，调用方自报的电脑名只用于展示。
    if let Some(host) = body["pair_hostname"].as_str() {
        let name: String = host.chars().filter(|c| !c.is_control()).take(255).collect();
        ctx.st.audit.log(
            &ctx.ip,
            &ctx.caller,
            "pair",
            true,
            json!({"hostname": name.trim()}),
        );
    }
    if let Some(p) = &ctx.restricted {
        return json!({
            "restricted": true, "version": http::VERSION,
            "preset": p.preset, "read_project_env": p.read_project_env,
            "sandbox": p.sandbox,
            "sandbox_network": ctx.st.cfg.policy.sandboxes.get(&p.workspace).filter(|_| p.sandbox).map(|s| if ctx.network {&s.network}else{&config::SandboxNetwork::None}),
            "write":ctx.writable,
            "os": std::env::consts::OS, "arch": std::env::consts::ARCH,
            "shell": platform::default_shell().name(),
            "features": ["exec_stdin", "put_stream", "sync"],
            "net_proxy": false, "port_forward": false,
            "caller_no_relay": ctx.no_relay,
            "workspaces": [{"name": p.workspace}], "default_workspace": p.workspace,
            "upload": p.upload, "download": p.download,
        });
    }
    let mut v = info_base(ctx);
    if ctx.relayed {
        v["via_hub"] = json!(true);
    }
    if let (Some(obj), Value::Object(extra)) = (v.as_object_mut(), ctx.st.execenv.info()) {
        obj.extend(extra);
    }
    // 只在异常时出现，正常情况下不占 token
    if let Some(e) = &ctx.st.config_error {
        v["config_error"] = json!(e);
    }
    if ctx.st.ws.is_auto() {
        v["auto_workspace"] = json!(true);
    }
    // 调用方报上自己的证书指纹时，告诉它本机登记了它没有、用的是哪些令牌（只给 sha256，
    // 与它自己 tokens.toml 里存的一致）。调用方据此判断能否反向访问。
    if let Some(fp) = body["fingerprint"].as_str() {
        if let Ok(peers) = config::load_peers(&ctx.st.home) {
            let mine: Vec<String> = peers
                .peers
                .values()
                .filter(|p| p.fingerprint.eq_ignore_ascii_case(fp))
                .map(|p| util::sha256_hex(p.token.as_bytes()))
                .collect();
            v["registered_caller"] = json!(mine);
        }
    }
    v
}

fn info_base(ctx: &Ctx) -> Value {
    let ws: Vec<Value> = ctx
        .st
        .ws
        .list()
        .map(|(n, p)| json!({"name": n, "path": p.to_string_lossy()}))
        .collect();
    json!({
        "node_name": ctx.st.cfg.node_name(),
        "node_id": ctx.st.cfg.node_id,
        "version": http::VERSION,
        "pid": std::process::id(),
        "started": ctx.st.started,
        "running_jobs": ctx.st.jobs.running_count(),
        // 重启/升级时后台任务能否继续运行（upgrade 据此决定是否需要 --force）
        "jobs_survive_restart": upgrade::jobs_survive_restart(),
        "hostname": platform::hostname(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "shell": platform::default_shell().name(),
        // exec 以 serve 进程的身份运行：路径权限只约束文件类接口，不约束 exec
        "exec_user": platform::current_user(),
        "exec_elevated": platform::is_elevated(),
        "features": FEATURES,
        "net_proxy": ctx.st.cfg.policy.net_proxy,
        "port_forward": ctx.st.cfg.policy.port_forward,
        "desktop": {"supported": crate::desktop::supported(), "capture_allowed": ctx.st.cfg.policy.desktop_capture},
        // 本次调用方及其限制：no_relay 时在本机 exec 里不能再调用 agent-cli-x 访问其他节点
        "caller": ctx.caller,
        "caller_no_relay": ctx.no_relay,
        "workspaces": ws,
        "default_workspace": ctx.st.ws.default_name(),
        "deny_paths": ctx.st.ws.deny_rules(),
        "path_rules": ctx.st.ws.perm_rules().into_iter()
            .map(|(path, allow)| json!({"path": path, "allow": allow}))
            .collect::<Vec<_>>(),
        "deny_commands": ctx.st.cfg.policy.deny_commands,
        "default_timeout_secs": ctx.st.cfg.policy.default_timeout_secs,
        "max_timeout_secs": ctx.st.cfg.policy.max_timeout_secs,
        "prewarm": {
            "shell": ctx.st.warm.shell().map(|s| s.name()),
            "size": ctx.st.warm.size(),
            "auto": ctx.st.cfg.policy.prewarm_shells.is_none(),
            "idle": ctx.st.warm.idle_count(),
            "idle_secs": ctx.st.cfg.policy.prewarm_idle_secs,
        },
    })
}

#[cfg(test)]
mod connection_tests {
    use super::*;

    #[test]
    fn code_expiry_stops_only_without_other_access() {
        let c = |valid, expired: &[&str], permanent| auth::Codes {
            valid,
            expired: expired.iter().map(|s| s.to_string()).collect(),
            permanent,
        };
        assert!(should_stop_on_expiry(true, &c(0, &["g"], 0)));
        // 启动时就已过期（如开机自启）：不因残留的过期码停止
        assert!(!should_stop_on_expiry(false, &c(0, &["g"], 0)));
        assert!(!should_stop_on_expiry(true, &c(1, &["g"], 0)));
        assert!(!should_stop_on_expiry(true, &c(0, &["g"], 1)));
        // 授权码被手动吊销（不是到期）：不停止
        assert!(!should_stop_on_expiry(true, &c(0, &[], 0)));
    }

    #[test]
    fn rejected_drain_has_a_total_deadline_even_with_continuous_data() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut writer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        writer
            .set_write_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let (mut reader, _) = listener.accept().unwrap();
        let sender = thread::spawn(move || {
            for _ in 0..100 {
                if writer.write_all(&[1u8; 1024]).is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        });
        let started = Instant::now();
        drain_rejected(&mut reader, started + Duration::from_millis(100));
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(reader);
        sender.join().unwrap();
    }

    #[test]
    fn admission_is_atomic_and_releases_capacity() {
        let active = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(std::sync::Barrier::new(MAX_CONNECTIONS + 17));
        let handles: Vec<_> = (0..MAX_CONNECTIONS + 16)
            .map(|_| {
                let active = Arc::clone(&active);
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    let permit = ActiveGuard::acquire(&active);
                    barrier.wait();
                    permit
                })
            })
            .collect();
        barrier.wait();
        assert_eq!(active.load(Ordering::SeqCst), MAX_CONNECTIONS);
        assert!(ActiveGuard::acquire(&active).is_none());
        let permits: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(
            permits.iter().filter(|p| p.is_some()).count(),
            MAX_CONNECTIONS
        );
        drop(permits);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert!(ActiveGuard::acquire(&active).is_some());
    }
}
