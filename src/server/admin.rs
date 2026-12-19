//! 运维接口：重启服务（/v1/restart）、停止本机服务（/v1/stop）、不停机更换监听端口（/v1/port）与重启前的配置预检。
//!
//! 换端口分两步，先通后切：
//! 1. `open`：在新端口上额外开一个监听器（旧端口照常服务），120 秒内未确认自动关闭；
//! 2. `commit`：必须**经由新端口**发来，证明调用方连得上新端口，再写入 config.toml 并关闭旧端口。
//!
//! 新端口被外部防火墙/安全组拦住时 commit 到不了，旧端口保持不变，不会失联。

use super::{upgrade, Ctx, State};
use crate::config;
use crate::error::{AppError, Result};
use crate::{firewall, http, platform, tls};
use serde_json::{json, Value};
use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// 新端口等待确认的时间。
const PENDING_SECS: u64 = 120;

/// 监听线程检查停止标志的间隔（关闭监听器最多等这么久）。
const ACCEPT_POLL_MS: i32 = 500;

/// 一个监听器：设置 stop 后，监听线程在下一次醒来时退出并释放端口。
pub struct ListenerHandle {
    pub addr: String,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<thread::JoinHandle<()>>>,
}

impl ListenerHandle {
    /// 停止监听并等监听线程退出（端口随之释放，可立即重新使用）。
    fn close(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let t = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(t) = t {
            let _ = t.join();
        }
    }
}

struct Pending {
    id: u64,
    port: u16,
    handle: ListenerHandle,
}

#[derive(Default)]
struct NetInner {
    active: Option<ListenerHandle>,
    pending: Option<Pending>,
}

/// 当前监听器与待确认的新端口。
#[derive(Default)]
pub struct Net {
    inner: Mutex<NetInner>,
    next_id: AtomicU64,
}

impl Net {
    fn lock(&self) -> std::sync::MutexGuard<'_, NetInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_active(&self, h: ListenerHandle) {
        self.lock().active = Some(h);
    }

    pub fn listen(&self) -> String {
        self.lock()
            .active
            .as_ref()
            .map(|h| h.addr.clone())
            .unwrap_or_default()
    }
}

/// 在独立线程上接受连接。不用阻塞的 accept：定期醒来检查停止标志，
/// 这样关闭监听器不依赖“连自己一次”来唤醒（本机防火墙拦截回环连接时会失败）。
pub fn spawn_accept(st: &Arc<State>, listener: TcpListener, addr: &str) -> Result<ListenerHandle> {
    let stop = Arc::new(AtomicBool::new(false));
    let (st, flag) = (Arc::clone(st), Arc::clone(&stop));
    let t = thread::spawn(move || {
        while !flag.load(Ordering::SeqCst) {
            match platform::wait_readable(&listener, ACCEPT_POLL_MS) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
            }
            if flag.load(Ordering::SeqCst) {
                break;
            }
            let Ok((tcp, _)) = listener.accept() else {
                continue;
            };
            super::spawn_connection(&st, tcp);
        }
    });
    Ok(ListenerHandle {
        addr: addr.to_string(),
        stop,
        thread: Mutex::new(Some(t)),
    })
}

/// 用当前代码完整校验一遍配置（与 serve 启动时相同），不通过则说明重启后起不来。
pub fn preflight(home: &Path) -> Result<()> {
    let r = (|| {
        let cfg = config::load_config(home)?;
        super::workspace::Workspaces::new(&cfg, home)?;
        tls::server_config(home)?;
        Ok(())
    })();
    r.map_err(|e: AppError| {
        AppError::config(format!(
            "{}\nConfig invalid, serve would fail to start after restart; cancelled. Fix and retry (validate on that machine with `agent-cli-x serve --check`)",
            e.message.trim_end()
        ))
    })
}

/// `/v1/restart`：预检配置 → 返回响应 → 重启自身。
pub fn restart<W: Write>(ctx: &Ctx, body: Value, w: &mut W) {
    let force = body["force"].as_bool().unwrap_or(false);
    let res = upgrade::jobs_on_restart(ctx, force, "restart").and_then(|(interrupted, kept)| {
        preflight(&ctx.st.home)?;
        Ok(json!({
            "pid": std::process::id(),
            "restart": upgrade::restart_mode(),
            "interrupted_jobs": interrupted,
            "kept_jobs": kept,
        }))
    });
    ctx.st.audit.log(
        &ctx.ip,
        &ctx.caller,
        "restart",
        res.is_ok(),
        res.as_ref()
            .map_or_else(|e| json!({"error": e.message}), |v| v.clone()),
    );
    match res {
        Ok(v) => {
            crate::slog!("restart requested by {}@{}", ctx.caller, ctx.ip);
            let _ = http::write_json(w, 200, &v);
            let _ = w.flush();
            upgrade::schedule_restart();
        }
        Err(e) => {
            let _ = http::write_error(w, &e);
        }
    }
}

/// `/v1/stop`：仅接受本机请求（停止后无法远程再启动）→ 返回响应 → 退出进程（退出码 0，
/// systemd `Restart=on-failure` 与计划任务都不会再拉起）。
pub fn stop<W: Write>(ctx: &Ctx, body: Value, w: &mut W) {
    let force = body["force"].as_bool().unwrap_or(false);
    let res = if ctx.same_host {
        upgrade::jobs_on_restart(ctx, force, "stop").map(|(interrupted, kept)| {
            json!({
                "pid": std::process::id(),
                "interrupted_jobs": interrupted,
                "kept_jobs": kept,
            })
        })
    } else {
        Err(AppError::denied(
            "stop is only accepted from the machine itself (nobody could start serve again remotely); run `agent-cli-x stop` there, or use `agent-cli-x restart <peer>`",
        ))
    };
    ctx.st.audit.log(
        &ctx.ip,
        &ctx.caller,
        "stop",
        res.is_ok(),
        res.as_ref()
            .map_or_else(|e| json!({"error": e.message}), |v| v.clone()),
    );
    match res {
        Ok(v) => {
            crate::slog!("stop requested by {}@{}", ctx.caller, ctx.ip);
            let _ = http::write_json(w, 200, &v);
            let _ = w.flush();
            // 留出时间让响应发送完、连接正常关闭
            thread::spawn(|| {
                thread::sleep(Duration::from_millis(500));
                crate::slog!("stopped");
                std::process::exit(0);
            });
        }
        Err(e) => {
            let _ = http::write_error(w, &e);
        }
    }
}

/// `/v1/workspace`：`{"action": "add"|"remove", "name", "path"?, "default"?, "allow"?, "force"?}`。
/// 已授权的调用方即可登记目录（exec 本就以 serve 用户全权限运行，工作区是防误操作的护栏，
/// 不是安全边界）；校验通过才写入 config.toml，然后与 /v1/restart 一样重启自身生效。
pub fn workspace<W: Write>(ctx: &Ctx, body: Value, w: &mut W) {
    let home = &ctx.st.home;
    let res = (|| {
        let name = body["name"].as_str().unwrap_or_default();
        let (text, mut v) = match body["action"].as_str() {
            Some("add") => crate::wsconfig::plan_add(
                home,
                name,
                body["path"].as_str().unwrap_or_default(),
                body["default"].as_bool().unwrap_or(false),
                body["allow"].as_str(),
            )?,
            Some("remove") => crate::wsconfig::plan_remove(home, name)?,
            _ => return Err(AppError::bad_request("action must be add or remove")),
        };
        let force = body["force"].as_bool().unwrap_or(false);
        let (interrupted, kept) = upgrade::jobs_on_restart(ctx, force, "workspace change")?;
        crate::wsconfig::save(home, &text)?;
        v["restart"] = json!(upgrade::restart_mode());
        v["interrupted_jobs"] = json!(interrupted);
        v["kept_jobs"] = json!(kept);
        Ok(v)
    })();
    ctx.st.audit.log(
        &ctx.ip,
        &ctx.caller,
        "workspace",
        res.is_ok(),
        res.as_ref().map_or_else(
            |e| json!({"request": body, "error": e.message}),
            |v| v.clone(),
        ),
    );
    match res {
        Ok(v) => {
            crate::slog!(
                "workspace {} {} by {}@{}",
                body["action"].as_str().unwrap_or_default(),
                v["workspace"].as_str().unwrap_or_default(),
                ctx.caller,
                ctx.ip
            );
            let _ = http::write_json(w, 200, &v);
            let _ = w.flush();
            upgrade::schedule_restart();
        }
        Err(e) => {
            let _ = http::write_error(w, &e);
        }
    }
}

/// `/v1/port`：`{"action": "open"|"commit"|"abort", "port": N}`。
pub fn port(ctx: &Ctx, body: Value) -> Result<Value> {
    let action = body["action"].as_str().unwrap_or_default();
    if action == "abort" {
        let p = ctx.st.net.lock().pending.take();
        if let Some(p) = &p {
            p.handle.close();
            crate::slog!("new port {} revoked", p.handle.addr);
            release_port(&ctx.st, p.port);
        }
        return Ok(json!({"aborted": p.is_some()}));
    }
    let port = body["port"]
        .as_u64()
        .filter(|p| (1..=65535).contains(p))
        .ok_or_else(|| AppError::bad_request("invalid port (1-65535)"))? as u16;
    match action {
        "open" => open(ctx, port),
        "commit" => commit(ctx, port),
        other => Err(AppError::bad_request(format!("unknown action `{other}`"))),
    }
}

fn open(ctx: &Ctx, port: u16) -> Result<Value> {
    let st = &ctx.st;
    if let Some(e) = &st.config_error {
        return Err(AppError::conflict(format!(
            "Running on the last good config (config.toml invalid: {e}); fix config.toml before changing the port"
        )));
    }
    let cur = st.net.listen();
    let addr = config::with_port(&cur, port);
    if addr == cur {
        return Err(AppError::bad_request(format!("already listening on {cur}")));
    }
    let listener = TcpListener::bind(&addr).map_err(|e| match e.kind() {
        std::io::ErrorKind::AddrInUse => {
            AppError::conflict(format!("port {port} is in use by another program; pick another"))
        }
        // Windows 对系统保留（Hyper-V 等排除范围）或被独占的端口返回 WSAEACCES
        std::io::ErrorKind::PermissionDenied => AppError::conflict(format!(
            "port {port} is reserved by the system or held exclusively by another program; pick another \
(on Windows see reserved ranges with `netsh int ipv4 show excludedportrange protocol=tcp`)"
        )),
        _ => AppError::io(format!("listen on {addr} failed: {e}")),
    })?;
    let handle = spawn_accept(st, listener, &addr)?;
    let id = st.net.next_id.fetch_add(1, Ordering::SeqCst);
    let old = st.net.lock().pending.replace(Pending { id, port, handle });
    if let Some(old) = old {
        old.handle.close();
    }
    // 超时未确认：关闭新端口，旧端口不受影响
    let st2 = Arc::clone(st);
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(PENDING_SECS));
        let mut g = st2.net.lock();
        if g.pending.as_ref().is_some_and(|p| p.id == id) {
            if let Some(p) = g.pending.take() {
                p.handle.close();
                crate::slog!("new port {} not confirmed in time, closed", p.handle.addr);
                // release_port 要再次取锁
                drop(g);
                release_port(&st2, p.port);
            }
        }
    });

    let fw = firewall::ensure(&st.home, port);
    if fw == firewall::Status::Added {
        crate::slog!("firewall: {}", firewall::added_msg(port));
    }
    crate::slog!(
        "listening on {addr}, awaiting confirmation ({}@{})",
        ctx.caller,
        ctx.ip
    );
    let mut v = json!({
        "listen": addr,
        "old_listen": cur,
        "firewall": fw.name(),
        "expires_secs": PENDING_SECS,
    });
    if fw.needs_action() {
        v["firewall_cmd"] = json!(firewall::open_cmd(port));
    }
    Ok(v)
}

fn addr_port(addr: &str) -> Option<u16> {
    addr.rsplit(':').next()?.parse().ok()
}

/// 回收不再监听的端口的防火墙规则（只删本程序加的；当前监听端口不动）。
fn release_port(st: &State, port: u16) {
    let Some(current) = addr_port(&st.net.listen()) else {
        return;
    };
    if firewall::release(&st.home, port, current) {
        crate::slog!("removed inbound firewall rule for unused TCP {port}");
    }
}

fn commit(ctx: &Ctx, port: u16) -> Result<Value> {
    let st = &ctx.st;
    let mut g = st.net.lock();
    if g.pending.as_ref().is_none_or(|p| p.port != port) {
        return Err(AppError::conflict(format!(
            "no pending port {port} (may have exceeded {PENDING_SECS}s). Run set-port again"
        )));
    }
    if ctx.local_port != port {
        return Err(AppError::conflict(format!(
            "confirm must be sent via new port {port} (this came from port {})",
            ctx.local_port
        )));
    }
    let p = g.pending.take().expect("checked above");
    if let Err(e) = config::replace_config_listen(&st.home, &p.handle.addr) {
        p.handle.close();
        return Err(e);
    }
    config::save_last_good(&st.home);
    let new_addr = p.handle.addr.clone();
    let old = g.active.replace(p.handle);
    drop(g);
    let old_addr = old.as_ref().map(|h| h.addr.clone()).unwrap_or_default();
    if let Some(h) = old {
        // 已建立的连接不受影响，只是不再接受新连接
        h.close();
    }
    crate::slog!(
        "listen address changed from {old_addr} to {new_addr} ({}@{}), saved to config.toml",
        ctx.caller,
        ctx.ip
    );
    ctx.st.audit.log(
        &ctx.ip,
        &ctx.caller,
        "set_port",
        true,
        json!({"old": old_addr, "new": new_addr}),
    );
    if let Some(old_port) = addr_port(&old_addr) {
        release_port(st, old_port);
    }
    Ok(json!({"listen": new_addr, "old_listen": old_addr}))
}
