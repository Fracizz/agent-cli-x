//! `forward`：把对端回环地址上的 TCP 端口映射到本机 127.0.0.1（开发服务器、调试端口、数据库）。
//!
//! 每个本地连接单独开一条到对端 `/v1/forward` 的 TLS 隧道。给出 `-- 命令` 时只在命令运行期间转发，
//! 命令的退出码即本命令的退出码；否则一直转发到进程被结束（Ctrl+C）。

use super::proxy::{exit_code, resolve_program, size};
use super::Client;
use crate::error::{AppError, Result};
use crate::tunnel;
use rustls::StreamOwned;
use serde_json::json;
use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const CALL: Duration = Duration::from_secs(30);
const BUSY_RETRIES: u32 = 40;
const BUSY_WAIT: Duration = Duration::from_millis(500);
const MAX_REPORTS: usize = 5;
/// 与对端相同：开发服务器的 WebSocket 等可能长时间无数据。
const LIMITS: tunnel::Limits = tunnel::Limits {
    idle: Duration::from_secs(3600),
    linger: Duration::from_secs(60),
};

/// 一条映射：本机端口 → 对端端口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    pub local: u16,
    pub remote: u16,
}

/// `5173`（两端同号）或 `15173:5173`（本机:对端）。
pub fn parse_spec(s: &str) -> Result<Spec> {
    let port = |p: &str| {
        p.trim()
            .parse::<u16>()
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| {
                AppError::bad_request(format!(
                    "bad port spec `{s}`: use PORT or LOCAL:REMOTE, e.g. 5173 or 15173:5173"
                ))
            })
    };
    match s.split_once(':') {
        Some((l, r)) => Ok(Spec {
            local: port(l)?,
            remote: port(r)?,
        }),
        None => {
            let p = port(s)?;
            Ok(Spec {
                local: p,
                remote: p,
            })
        }
    }
}

struct Shared {
    client: Client,
    connections: AtomicUsize,
    failures: AtomicUsize,
    bytes: tunnel::Counters,
    reported: Mutex<Vec<String>>,
}

pub fn run(client: Client, specs: &[String], command: &[String], json_output: bool) -> Result<i32> {
    let specs: Vec<Spec> = specs.iter().map(|s| parse_spec(s)).collect::<Result<_>>()?;
    let name = client.name.clone();
    // 先各连一次：不支持 / 被策略拒绝直接失败；对端端口暂时没人监听只提示（服务可能稍后才启动）
    let mut warnings = Vec::new();
    for s in &specs {
        match open(&client, s.remote) {
            Ok(_) => {}
            Err(e) if e.code == "not_found" => warnings.push(e.to_string()),
            Err(e) => return Err(e),
        }
    }
    let mut listeners = Vec::new();
    for s in &specs {
        let l = TcpListener::bind(("127.0.0.1", s.local)).map_err(|e| {
            let other = if s.local < 55000 {
                s.local + 10000
            } else {
                s.local - 10000
            };
            AppError::conflict(format!(
                "cannot listen on 127.0.0.1:{}: {e}; use another local port, e.g. {other}:{}",
                s.local, s.remote
            ))
        })?;
        listeners.push((l, s.remote));
        // localhost 可能先解析成 ::1（Node 17+）；IPv6 回环没有时忽略
        if let Ok(l6) = TcpListener::bind(("::1", s.local)) {
            listeners.push((l6, s.remote));
        }
    }
    let shared = Arc::new(Shared {
        client,
        connections: AtomicUsize::new(0),
        failures: AtomicUsize::new(0),
        bytes: tunnel::Counters::default(),
        reported: Mutex::new(Vec::new()),
    });
    // 与之后连接失败的报告共用去重，同一原因只出现一次
    for w in &warnings {
        report(&shared, w);
    }
    for (l, remote) in listeners {
        let shared = Arc::clone(&shared);
        thread::Builder::new().spawn(move || accept(&shared, l, remote))?;
    }
    let mapping: Vec<String> = specs
        .iter()
        .map(|s| format!("127.0.0.1:{} -> {name}:{}", s.local, s.remote))
        .collect();
    let Some(program) = command.first() else {
        if json_output {
            let list: Vec<_> = specs
                .iter()
                .map(|s| json!({"local": s.local, "remote": s.remote}))
                .collect();
            println!("{}", json!({"peer": name, "forward": list}));
        } else {
            eprintln!("Forwarding {} (until stopped)", mapping.join(", "));
        }
        loop {
            thread::park();
        }
    };
    let status = Command::new(resolve_program(program))
        .args(&command[1..])
        .status()
        .map_err(|e| {
            let msg = format!(
                "cannot run `{program}`: {e} (shell built-ins need a shell: -- pwsh -c \"...\" / -- sh -c '...')"
            );
            match e.kind() {
                std::io::ErrorKind::NotFound => AppError::not_found(msg),
                _ => AppError::io(msg),
            }
        })?;
    let n = shared.connections.load(Ordering::SeqCst);
    let failed = shared.failures.load(Ordering::SeqCst);
    let down = shared.bytes.received.load(Ordering::SeqCst);
    let up = shared.bytes.sent.load(Ordering::SeqCst);
    if json_output {
        eprintln!(
            "{}",
            json!({"peer": name, "connections": n, "failed": failed, "bytes_down": down, "bytes_up": up})
        );
    } else {
        let failed = match failed {
            0 => String::new(),
            f => format!(", {f} failed"),
        };
        eprintln!(
            "[agent-cli-x forward {}: {n} connections{failed}, {} down, {} up]",
            mapping.join(", "),
            size(down),
            size(up)
        );
    }
    Ok(exit_code(status))
}

fn accept(shared: &Arc<Shared>, listener: TcpListener, remote: u16) {
    for local in listener.incoming() {
        let Ok(local) = local else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        let worker = Arc::clone(shared);
        let _ = thread::Builder::new().spawn(move || handle(&worker, local, remote));
    }
}

fn handle(shared: &Shared, local: TcpStream, remote: u16) {
    let _ = local.set_nodelay(true);
    let tunnel_stream = match open(&shared.client, remote) {
        Ok(r) => r,
        Err(e) => {
            shared.failures.fetch_add(1, Ordering::SeqCst);
            report(shared, &e.to_string());
            return;
        }
    };
    shared.connections.fetch_add(1, Ordering::SeqCst);
    let early = tunnel_stream.buffer().to_vec();
    let StreamOwned { conn, sock } = tunnel_stream.into_inner();
    let _ = tunnel::pump(
        conn.into(),
        &sock,
        &local,
        &[],
        &early,
        LIMITS,
        &shared.bytes,
    );
}

fn open(client: &Client, port: u16) -> Result<BufReader<super::Stream>> {
    let body = json!({"port": port});
    let mut tries = 0;
    loop {
        match client.download("/v1/forward", &body, CALL) {
            Err(e) if e.code == "busy" && tries < BUSY_RETRIES => {
                tries += 1;
                thread::sleep(BUSY_WAIT);
            }
            other => return other,
        }
    }
}

fn report(shared: &Shared, message: &str) {
    let message: String = message.chars().take(300).collect();
    let mut seen = shared.reported.lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() > MAX_REPORTS || seen.contains(&message) {
        return;
    }
    if seen.len() == MAX_REPORTS {
        eprintln!("[agent-cli-x forward: further connection errors suppressed]");
    } else {
        eprintln!("[agent-cli-x forward: {message}]");
    }
    seen.push(message);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_specs() {
        assert_eq!(
            parse_spec("5173").unwrap(),
            Spec {
                local: 5173,
                remote: 5173
            }
        );
        assert_eq!(
            parse_spec("15173:5173").unwrap(),
            Spec {
                local: 15173,
                remote: 5173
            }
        );
        for bad in ["0", "x", "1:0", "70000", ":80", "80:"] {
            assert!(parse_spec(bad).is_err(), "{bad}");
        }
    }
}
