//! 命令执行：非交互、流式回传（NDJSON）、超时与断连时杀掉整棵进程树。

use super::Ctx;
use crate::decode::StreamDecoder;
use crate::error::{AppError, Result};
use crate::http;
use crate::platform::{self, KillHandle, Shell};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
struct ExecReq {
    cmd: String,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    shell: Option<String>,
    #[serde(default)]
    timeout_secs: Option<u64>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    /// 命令的标准输入（Base64）；未给出时为空输入。
    #[serde(default)]
    stdin_b64: Option<String>,
}

/// 主进程退出后，等待后台孙进程释放输出管道的最长时间。
pub(super) const DRAIN_AFTER_EXIT: Duration = Duration::from_secs(2);
pub(super) const POLL: Duration = Duration::from_millis(200);

fn collapse_lower(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn is_boundary(c: Option<char>) -> bool {
    match c {
        None => true,
        Some(c) => c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '`' | '"' | '\''),
    }
}

/// 黑名单命令：合并空白、忽略大小写后按词边界匹配。
pub fn denied_command(cmd: &str, rules: &[String]) -> Option<String> {
    let text = collapse_lower(cmd);
    for rule in rules {
        let pat = collapse_lower(rule);
        if pat.is_empty() {
            continue;
        }
        let mut from = 0;
        while let Some(pos) = text[from..].find(&pat) {
            let s = from + pos;
            let e = s + pat.len();
            if is_boundary(text[..s].chars().last()) && is_boundary(text[e..].chars().next()) {
                return Some(rule.clone());
            }
            from = s + pat.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        }
    }
    None
}

/// This plan comes only from the authenticated server, never from ExecReq.
/// Serialize it for the job runner so both execution paths use identical rules.
#[derive(Serialize, Deserialize)]
pub(super) enum Execution {
    Normal,
    Restricted,
    Sandbox(super::sandbox::Sandbox),
}

impl Execution {
    fn resolve(ctx: &Ctx, root: &std::path::Path) -> Result<Self> {
        let Some(p) = &ctx.restricted else {
            return Ok(Self::Normal);
        };
        if !p.sandbox {
            return Ok(Self::Restricted);
        }
        let policy = ctx
            .st
            .cfg
            .policy
            .sandboxes
            .get(&p.workspace)
            .ok_or_else(|| AppError::denied("sandbox policy missing"))?;
        let mut policy = policy.clone();
        if !ctx.network {
            policy.network = crate::config::SandboxNetwork::None;
        }
        Ok(Self::Sandbox(super::sandbox::Sandbox {
            root: root.to_owned(),
            policy,
            read_only: !ctx.writable,
        }))
    }

    pub fn sandboxed(&self) -> bool {
        matches!(self, Self::Sandbox(_))
    }

    fn clean_env(&self) -> bool {
        cfg!(target_os = "linux") && !matches!(self, Self::Normal)
    }

    pub fn command(
        &self,
        shell: Shell,
        cmd: &str,
        prelude: &str,
        cwd: &std::path::Path,
        env: &BTreeMap<String, String>,
    ) -> Result<Command> {
        let mut command = match self {
            Self::Sandbox(sandbox) => sandbox.command(shell, cmd, cwd)?,
            _ => {
                let mut c = platform::build_command(shell, cmd, prelude, self.clean_env())?;
                c.current_dir(cwd);
                c
            }
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        apply_base_env(&mut command);
        command.envs(env);
        Ok(command)
    }

    fn environment(
        &self,
        ctx: &Ctx,
        extra: BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>> {
        let mut env = if self.sandboxed() {
            if extra.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "CI" | "NODE_ENV" | "RUST_LOG" | "CARGO_TERM_COLOR" | "PYTHONDONTWRITEBYTECODE"
                )
            }) {
                return Err(AppError::denied("sandbox: unsupported build variable"));
            }
            BTreeMap::from([
                ("HOME".into(), "/home/dev".into()),
                ("TMPDIR".into(), "/tmp".into()),
                ("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into()),
                ("USER".into(), "dev".into()),
                ("LOGNAME".into(), "dev".into()),
            ])
        } else if self.clean_env() {
            // Keep tool discovery and the owner's normal Git/sshctl locations.
            // Never copy the entire login or service environment into a job.
            let login = ctx.st.execenv.vars();
            let mut vars = BTreeMap::new();
            let service_path = std::env::var("PATH").ok();
            if let Some(path) = super::execenv::restricted_path(
                login.get("PATH").map(String::as_str),
                service_path.as_deref(),
            ) {
                vars.insert("PATH".into(), path);
            }
            for k in [
                "HOME",
                "CARGO_HOME",
                "RUSTUP_HOME",
                "GOPATH",
                "GOROOT",
                "JAVA_HOME",
                "PNPM_HOME",
                "VIRTUAL_ENV",
                "SSHCTL_CONFIG",
                "XDG_CONFIG_HOME",
                "CODEX_HOME",
                "TMPDIR",
                "SSL_CERT_FILE",
                "SSL_CERT_DIR",
            ] {
                if let Some(value) = login.get(k).cloned().or_else(|| std::env::var(k).ok()) {
                    vars.insert(k.to_owned(), value);
                }
            }
            vars
        } else {
            ctx.st.execenv.vars()
        };
        env.extend(extra);
        if self.clean_env() {
            env.insert("LANG".into(), "C.UTF-8".into());
            // Preserve the service's time zone for builds, logs and scheduled work.
            // An unset TZ selects /etc/localtime. An empty TZ has different semantics.
            for key in ["TZ", "TZDIR"] {
                if let Ok(value) = std::env::var(key) {
                    env.insert(key.to_owned(), value);
                }
            }
        }
        if ctx.restricted.is_some() {
            for key in ["http_proxy", "https_proxy", "all_proxy"] {
                env.insert(key.to_owned(), String::new());
                env.insert(key.to_ascii_uppercase(), String::new());
            }
        }
        env.retain(|k, _| !k.eq_ignore_ascii_case(crate::config::NO_RELAY_ENV));
        if ctx.no_relay {
            let caller = if ctx.restricted.is_some() {
                "restricted"
            } else {
                &ctx.caller
            };
            env.insert(crate::config::NO_RELAY_ENV.to_string(), caller.to_owned());
        }
        Ok(env)
    }
}

pub(super) struct Prepared {
    pub execution: Execution,
    pub cmd: String,
    pub cwd_display: String,
    pub shell: Shell,
    pub timeout: Duration,
    /// 冷启动命令（未取到预热 shell 时使用）
    pub command: Command,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    /// PowerShell 命令前的准备语句（POSIX 工具别名），其他 shell 为空
    pub prelude: String,
    /// 要写入命令标准输入的数据；有数据时不使用预热 shell（它的 stdin 用来接收任务）
    pub stdin: Option<Vec<u8>>,
}

/// 所有命令共用的环境：尽量让工具以非交互、无颜色、无分页的方式运行。
pub(super) fn apply_base_env(c: &mut Command) {
    c.env("CI", "1")
        .env("NO_COLOR", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env("PAGER", "cat")
        .env("AGENT_CLI_X", "1")
        // 不继承 serve 自身环境里的借道标记，是否设置只由本次调用方决定
        .env_remove(crate::config::NO_RELAY_ENV);
    if cfg!(unix) {
        c.env("TERM", "dumb");
    }
}

/// 启动命令：优先使用预热 shell，否则冷启动。返回子进程以及是否用了预热 shell。
pub(super) fn spawn(ctx: &Ctx, p: &mut Prepared) -> std::io::Result<(Child, bool)> {
    if let Some(data) = p.stdin.take() {
        p.command.stdin(Stdio::piped());
        let mut child = p.command.spawn()?;
        if let Some(mut si) = child.stdin.take() {
            // 单独线程写入：命令不读 stdin 时写满管道会阻塞；写完（或命令退出）即关闭，命令读到 EOF
            thread::spawn(move || {
                let _ = si.write_all(&data);
            });
        }
        return Ok((child, false));
    }
    if p.execution.clean_env() || p.execution.sandboxed() {
        return p.command.spawn().map(|c| (c, false));
    }
    if let Some(mut child) = ctx.st.warm.take(p.shell) {
        let payload = platform::warm_payload(&p.cwd, &p.env, &p.cmd, &p.prelude);
        let sent = child
            .stdin
            .take()
            .is_some_and(|mut si| si.write_all(payload.as_bytes()).is_ok());
        // stdin 随即关闭：命令里读取 stdin 的程序得到 EOF，与冷启动的 Stdio::null 一致
        if sent {
            return Ok((child, true));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    p.command.spawn().map(|c| (c, false))
}

// Recognize one literal file argument only. Never hand an exempted command
// to a shell, a PATH-selected utility or the detached job log.
fn project_env_arg(command: &str) -> Option<&str> {
    if command.contains(['\n', '\r']) {
        return None;
    }
    let mut words = command.split_ascii_whitespace();
    if words.next()? != "cat" {
        return None;
    }
    let mut path = words.next()?;
    if path == "--" {
        path = words.next()?;
    }
    if words.next().is_some() {
        return None;
    }
    for q in ['\'', '"'] {
        if let Some(inner) = path.strip_prefix(q).and_then(|s| s.strip_suffix(q)) {
            path = inner;
            break;
        }
    }
    let path = path.strip_prefix("./").unwrap_or(path);
    let mut parts = path.rsplit('/');
    (parts.next()? == ".env"
        && parts.all(|p| {
            !p.is_empty()
                && !p.starts_with(['.', '-'])
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }))
    .then_some(path)
}

/// 校验并构造命令。前台 exec 与后台任务共用，超时默认值与上限由调用方给出。
pub(super) fn prepare(
    ctx: &Ctx,
    body: Value,
    default_timeout: u64,
    max_timeout: u64,
    foreground: bool,
) -> Result<Prepared> {
    let req: ExecReq = serde_json::from_value(body)
        .map_err(|e| AppError::bad_request(format!("bad params: {e}")))?;
    if req.cmd.trim().is_empty() {
        return Err(AppError::bad_request("empty command"));
    }
    let policy = &ctx.st.cfg.policy;
    if let Some(rule) = denied_command(&req.cmd, &policy.deny_commands) {
        return Err(AppError::denied(format!(
            "command matches denylist rule `{rule}`"
        )));
    }
    let spec = req.cwd.unwrap_or_default();
    if ctx.ws.is_empty() {
        return Err(super::workspace::Workspaces::none_configured(
            ctx.st.config_error.as_deref(),
        ));
    }
    if spec.is_empty() && ctx.ws.default_name().is_none() {
        return Err(AppError::bad_request(
            "no --cwd given and server has no default workspace",
        ));
    }
    let cwd = ctx.ws.resolve(&spec)?;
    if !cwd.abs.is_dir() {
        return Err(AppError::not_found(format!(
            "working dir not found: {}",
            cwd.display()
        )));
    }
    let shell = Shell::parse(req.shell.as_deref())?;
    let timeout = req
        .timeout_secs
        .unwrap_or(default_timeout)
        .clamp(1, max_timeout.max(1));
    let stdin = match &req.stdin_b64 {
        None => None,
        Some(b) => {
            let data = crate::util::base64_decode(b)
                .ok_or_else(|| AppError::bad_request("stdin_b64 is not valid Base64"))?;
            let max = policy.max_write_kb * 1024;
            if data.len() as u64 > max {
                return Err(AppError::bad_request(format!(
                    "stdin exceeds this peer's max_write_kb ({} KB); upload it with put and redirect the file in the command",
                    policy.max_write_kb
                )));
            }
            Some(data)
        }
    };
    let mut project_env = None;
    if let Some(profile) = &ctx.restricted {
        if cfg!(target_os = "linux")
            && foreground
            && profile.read_project_env
            && matches!(shell, Shell::Sh | Shell::Bash)
            && stdin.is_none()
            && req.env.is_empty()
        {
            project_env = project_env_arg(&req.cmd);
        }
        if project_env.is_none() {
            super::restricted::command(&req.cmd, stdin.as_deref(), shell)
                .map_err(|d| ctx.record_denial(d))?;
        }
        for (key, value) in &req.env {
            super::restricted::environment(key, value).map_err(|d| ctx.record_denial(d))?;
        }
        if req
            .env
            .keys()
            .any(|key| matches!(key.to_ascii_uppercase().as_str(), "TZ" | "TZDIR"))
        {
            return Err(AppError::denied(
                "restricted token: time zone override denied",
            ));
        }
        if req.env.keys().any(|k| {
            matches!(
                k.to_ascii_lowercase().as_str(),
                "http_proxy" | "https_proxy" | "all_proxy"
            )
        }) {
            return Err(AppError::denied(
                "restricted token: proxy environment denied",
            ));
        }
    }
    let prelude = if shell.is_powershell() {
        ctx.st.execenv.prelude().to_string()
    } else {
        String::new()
    };
    let execution = Execution::resolve(ctx, &cwd.root)?;
    let env = execution.environment(ctx, req.env)?;
    #[cfg(target_os = "linux")]
    let command = if let Some(path) = project_env {
        let rel = if cwd.rel.is_empty() {
            path.to_owned()
        } else {
            format!("{}/{path}", cwd.rel)
        };
        let (_, file) = ctx.ws.open_project_env(&format!("{}:{rel}", cwd.ws))?;
        let mut cat = Command::new("/bin/cat");
        cat.env_clear()
            .stdin(file)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cat
    } else {
        execution.command(shell, &req.cmd, &prelude, &cwd.abs, &env)?
    };
    #[cfg(not(target_os = "linux"))]
    let command = execution.command(shell, &req.cmd, &prelude, &cwd.abs, &env)?;
    Ok(Prepared {
        execution,
        cmd: req.cmd,
        cwd_display: cwd.display(),
        shell,
        timeout: Duration::from_secs(timeout),
        command,
        cwd: cwd.abs.clone(),
        env,
        prelude,
        stdin,
    })
}

/// 读到的时刻与数据。
pub(super) type Chunk = (Instant, Vec<u8>);

pub(super) fn spawn_reader<R: Read + Send + 'static>(
    mut r: R,
    kind: u8,
    tx: mpsc::Sender<(u8, Option<Chunk>)>,
) {
    thread::spawn(move || {
        let mut buf = vec![0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let chunk = (Instant::now(), buf[..n].to_vec());
                    if tx.send((kind, Some(chunk))).is_err() {
                        return;
                    }
                }
            }
        }
        let _ = tx.send((kind, None));
    });
}

fn send<W: Write>(w: &mut W, v: Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(&v).unwrap_or_default();
    line.push(b'\n');
    w.write_all(&line)?;
    w.flush()
}

fn send_text<W: Write>(w: &mut W, kind: u8, text: String) -> std::io::Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    send(
        w,
        json!({"t": if kind == 0 { "out" } else { "err" }, "d": text}),
    )
}

pub fn run<W: Write>(ctx: &Ctx, body: Value, w: &mut W) {
    let started = Instant::now();
    let policy = &ctx.st.cfg.policy;
    let mut p = match prepare(
        ctx,
        body,
        policy.default_timeout_secs,
        policy.max_timeout_secs,
        true,
    ) {
        Ok(p) => p,
        Err(e) => {
            ctx.st.audit.log(
                &ctx.ip,
                &ctx.caller,
                "exec",
                false,
                ctx.audit_detail(json!({"error": e.to_string()})),
            );
            let _ = http::write_error(w, &e);
            return;
        }
    };
    let mut access = crate::policy::Monitor::new(&ctx.st.home, &ctx.caller, ctx.permit.as_deref());
    if !access.valid() {
        let _ = http::write_error(w, &AppError::denied("execution authorization withdrawn"));
        return;
    }
    let (mut child, warm): (Child, bool) = match spawn(ctx, &mut p) {
        Ok(c) => c,
        Err(e) => {
            let err = AppError::io(format!("failed to start {}: {e}", p.shell.name()));
            ctx.st.audit.log(
                &ctx.ip,
                &ctx.caller,
                "exec",
                false,
                json!({"cmd": ctx.audit_command(&p.cmd), "cwd": p.cwd_display, "error": err.message}),
            );
            let _ = http::write_error(w, &err);
            return;
        }
    };
    let killer = KillHandle::attach(&child);
    let (tx, rx) = mpsc::channel();
    if let Some(out) = child.stdout.take() {
        spawn_reader(out, 0, tx.clone());
    }
    if let Some(err) = child.stderr.take() {
        spawn_reader(err, 1, tx.clone());
    }
    drop(tx);

    let fallback = platform::fallback_encoding();
    let mut decoders = [StreamDecoder::new(fallback), StreamDecoder::new(fallback)];
    let mut open = 2;
    let mut exited = None;
    let mut drain_deadline: Option<Instant> = None;
    let mut timed_out = false;
    let mut client_gone = false;
    let mut revoked = false;
    let deadline = started + p.timeout;

    let head_ok = http::write_head(w, 200, "application/x-ndjson").and_then(|_| w.flush());
    if head_ok.is_err() {
        client_gone = true;
    }

    while !client_gone {
        // 输出管道关闭不代表子进程已退出；继续轮询超时，且不在已断开的 channel 上忙等。
        let res = if open == 0 {
            thread::sleep(POLL);
            Ok(())
        } else {
            match rx.recv_timeout(POLL) {
                // 排空时限按读到数据的时刻算：调用方读得慢时，时限内已读到的积压仍要发完
                Ok((k, Some((read_at, bytes)))) => {
                    if drain_deadline.is_some_and(|d| read_at > d) {
                        break;
                    }
                    let text = decoders[k as usize].push(&bytes);
                    send_text(w, k, text)
                }
                Ok((k, None)) => {
                    open -= 1;
                    let text = decoders[k as usize].finish();
                    send_text(w, k, text)
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // 子进程已退出、管道仍被它的后代占着且没有新数据
                    if drain_deadline.is_some_and(|d| Instant::now() > d) {
                        break;
                    }
                    let a = decoders[0].flush_partial();
                    let b = decoders[1].flush_partial();
                    send_text(w, 0, a).and_then(|_| send_text(w, 1, b))
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    open = 0;
                    Ok(())
                }
            }
        };
        if res.is_err() {
            client_gone = true;
            break;
        }
        if exited.is_none() {
            if let Ok(Some(status)) = child.try_wait() {
                exited = Some(status);
                drain_deadline = Some(Instant::now() + DRAIN_AFTER_EXIT);
            }
        }
        if exited.is_some() && open == 0 {
            break;
        }
        if exited.is_none() && !access.valid() {
            revoked = true;
            killer.kill(&mut child);
            break;
        }
        if exited.is_none() && Instant::now() > deadline {
            timed_out = true;
            killer.kill(&mut child);
            break;
        }
    }
    if client_gone && exited.is_none() {
        // 调用方断开：不留孤儿进程
        killer.kill(&mut child);
    }
    let status = match exited {
        Some(s) => Some(s),
        None => child.wait().ok(),
    };
    let code = status.map(exit_code).unwrap_or(-1);
    let code = if revoked {
        102
    } else if timed_out {
        124
    } else {
        code
    };
    let ms = started.elapsed().as_millis() as u64;
    if !client_gone {
        let tail0 = decoders[0].finish();
        let tail1 = decoders[1].finish();
        let _ = send_text(w, 0, tail0);
        let _ = send_text(w, 1, tail1);
        let _ = send(
            w,
            json!({"t": "exit", "code": code, "ms": ms, "timed_out": timed_out, "shell": p.shell.name(), "warm": warm}),
        );
    }
    ctx.st.audit.log(
        &ctx.ip, &ctx.caller,
        "exec",
        !timed_out && code == 0,
        json!({"cmd": ctx.audit_command(&p.cmd), "cwd": p.cwd_display, "shell": p.shell.name(), "code": code, "ms": ms, "timed_out": timed_out, "client_gone": client_gone,"revoked":revoked, "warm": warm, "sandbox": p.execution.sandboxed()}),
    );
}

pub(super) fn exit_code(s: std::process::ExitStatus) -> i32 {
    if let Some(c) = s.code() {
        return c;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = s.signal() {
            return 128 + sig;
        }
    }
    -1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn preset_blocks_system_deletes() {
        let rules: Vec<String> = crate::config::policy_preset()
            .deny_commands
            .iter()
            .map(|s| s.to_string())
            .collect();
        if cfg!(windows) {
            assert!(denied_command(r"rd /s /q C:\", &rules).is_some());
            assert!(denied_command(r"Remove-Item -Recurse -Force C:\Windows", &rules).is_some());
            assert!(denied_command(r"rd /s /q C:\Users\me\tmp", &rules).is_none());
        } else {
            assert!(denied_command("rm -rf /etc", &rules).is_some());
            assert!(denied_command("rm -rf /etc/x.conf.bak", &rules).is_none());
        }
        assert!(denied_command("cargo build", &rules).is_none());
    }

    #[test]
    fn deny_command_word_boundary() {
        let r = rules(&["rm -rf /", "git push --force", "shutdown"]);
        assert!(denied_command("rm  -rf   /", &r).is_some());
        assert!(denied_command("cd x && RM -RF /", &r).is_some());
        assert!(denied_command("rm -rf /tmp/x", &r).is_none());
        assert!(denied_command("git push --force origin main", &r).is_some());
        assert!(denied_command("git push --force-with-lease", &r).is_none());
        assert!(denied_command("echo hi; shutdown", &r).is_some());
        assert!(denied_command("cargo build", &r).is_none());
    }
}
